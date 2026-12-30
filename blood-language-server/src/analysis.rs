//! Parses Blood files and resolves names to their declarations.
//!
//! Blood has no imports: every top-level declaration in a namespace is visible to every file in
//! the package, so a workspace-wide index of declarations answers most lookups. Local names
//! (parameters, `let` bindings, loop and pattern bindings) are resolved by walking up the tree.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

use tree_sitter::{Node, Parser, Tree};

/// A parsed file.
pub struct Document {
    pub text: String,
    pub tree: Tree,
    pub version: Option<i32>,
    line_starts: Vec<usize>,
}

impl Document {
    pub fn parse(text: String) -> Document {
        Self::parse_with(&mut Self::parser(), text)
    }

    fn parser() -> Parser {
        let mut parser = Parser::new();
        parser
            .set_language(&crate::grammar::LANGUAGE.into())
            .expect("the Blood grammar loads");
        parser
    }

    fn parse_with(parser: &mut Parser, text: String) -> Document {
        let tree = parser.parse(&text, None).expect("parsing returns a tree");
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        Document { text, tree, version: None, line_starts }
    }

    /// The byte offset of an LSP position, whose column counts UTF-16 code units.
    pub fn offset(&self, line: u32, character: u32) -> usize {
        let Some(&start) = self.line_starts.get(line as usize) else {
            return self.text.len();
        };
        let mut units = 0;
        for (i, c) in self.text[start..].char_indices() {
            if units >= character as usize || c == '\n' {
                return start + i;
            }
            units += c.len_utf16();
        }
        self.text.len()
    }

    /// The LSP position of a byte offset: a line and a column in UTF-16 code units.
    pub fn position(&self, offset: usize) -> (u32, u32) {
        let line = self.line_starts.partition_point(|&s| s <= offset) - 1;
        let start = self.line_starts[line];
        let character: usize = self.text[start..offset].chars().map(char::len_utf16).sum();
        (line as u32, character as u32)
    }

    fn text_of(&self, node: Node) -> &str {
        &self.text[node.byte_range()]
    }
}

/// A place in a file, as a byte range.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub path: PathBuf,
    pub start: usize,
    pub end: usize,
    pub start_position: (u32, u32),
    pub end_position: (u32, u32),
}

impl Target {
    pub fn new(path: &Path, document: &Document, start: usize, end: usize) -> Self {
        Self {
            path: path.to_path_buf(), start, end,
            start_position: document.position(start), end_position: document.position(end),
        }
    }
}

/// What a completion or declaration names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Variable,
    Function,
    Method,
    ImplMethod,
    Struct,
    Enum,
    Trait,
    EnumMember,
    Constant,
    Service,
    Layer,
    Field,
}

/// A suggestion for the text at the cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub label: String,
    pub kind: Kind,
    /// A short description, such as a function's signature or a local's type.
    pub detail: Option<String>,
    pub documentation: Option<String>,
    pub origin: Option<String>,
}

/// An inferred type to display after a binding name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeHint {
    pub offset: usize,
    pub label: String,
}

/// A callable's signature and the parameter selected at a call site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallSignature {
    pub label: String,
    pub parameters: Vec<String>,
    pub documentation: Option<String>,
    pub active_parameter: u32,
}

/// One replacement in the original source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceEdit {
    pub target: Target,
    pub replacement: String,
}

pub struct TypeProbe {
    pub binding: Target,
    pub hole: String,
    pub edits: Vec<SourceEdit>,
}

/// A verified edit plan and whether it must also pass a whole-workspace Blood compiler check
/// before the edit is offered.
pub struct RenameResult {
    pub edits: Vec<SourceEdit>,
    pub requires_compiler: bool,
    pub requires_blood_0_0_26: bool,
}

#[derive(Clone, Copy)]
enum RenameStyle {
    Lower,
    Upper,
    Any,
}

/// A top-level declaration or member. A payload field's owner includes both
/// the enum and variant, such as `Reply.Ok`.
#[derive(Debug, Clone)]
pub(crate) struct Declaration {
    pub(crate) owner: Option<String>,
    pub(crate) name: String,
    pub(crate) kind: Kind,
    detail: Option<String>,
    /// The namespace it is declared in: the file's `namespace`, or the prefix of a dotted name
    /// such as `regex.ucd` in `fn regex.ucd.gc_mask`.
    pub(crate) namespace: Option<String>,
    /// A field's or constant's type, or a function's return type.
    value_type: Option<String>,
    pub(crate) target: Target,
    /// Trait and operation declarations for a concrete method body.
    trait_origins: Option<Box<[Target; 2]>>,
    concrete_trait_operation: bool,
    generic_function: bool,
}

struct FileIndex {
    declarations: Vec<Declaration>,
    implementations: Vec<IndexedImpl>,
    has_implementations: bool,
    has_syntax_errors: bool,
    fingerprint: u64,
}

impl FileIndex {
    fn new(path: &Path, document: &Document) -> Self {
        let mut declarations = Vec::new();
        let items = named_children(document.tree.root_node());
        let namespace = document_namespace(document);
        collect_declarations(path, document, &items, &namespace, &mut declarations);
        let has_implementations = items.iter().any(|item| matches!(item.kind(), "impl_item" | "layer_item"));
        let implementations = items.into_iter().filter(|item| item.kind() == "impl_item")
            .filter_map(|item| index_impl(path, document, item, &namespace)).collect();
        Self {
            declarations, implementations, has_implementations,
            has_syntax_errors: document.tree.root_node().has_error(),
            fingerprint: fingerprint(&document.text),
        }
    }
}

struct DeclarationIndex {
    items: Vec<Declaration>,
    by_name: OnceCell<HashMap<String, Vec<usize>>>,
}

impl DeclarationIndex {
    fn named(&self, name: &str) -> impl Iterator<Item = &Declaration> {
        let by_name = self.by_name.get_or_init(|| {
            let mut by_name = HashMap::<String, Vec<usize>>::new();
            for (position, declaration) in self.items.iter().enumerate() {
                if let Some(positions) = by_name.get_mut(&declaration.name) {
                    positions.push(position);
                } else {
                    by_name.insert(declaration.name.clone(), vec![position]);
                }
            }
            by_name
        });
        by_name.get(name).into_iter().flatten().map(|&position| &self.items[position])
    }
}

struct IndexedImpl {
    receiver: String,
    trait_path: String,
    namespace: Option<String>,
    methods: Vec<Declaration>,
}

fn fingerprint(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

pub struct Workspace {
    open: HashMap<PathBuf, Arc<Document>>,
    index: HashMap<PathBuf, FileIndex>,
    declarations: OnceCell<DeclarationIndex>,
    roots: Vec<PathBuf>,
    read: Box<dyn Fn(&Path) -> Option<String>>,
}

#[derive(Default)]
pub(crate) struct WorkspaceIndex {
    files: HashMap<PathBuf, FileIndex>,
}

pub(crate) struct StartupScan {
    pub(crate) result: crossbeam_channel::Receiver<WorkspaceIndex>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for StartupScan {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

enum UseScope<'a> {
    Document,
    Workspace,
    Rename(&'a str),
}

impl Workspace {
    pub fn new() -> Workspace {
        Workspace {
            open: HashMap::new(), index: HashMap::new(), declarations: OnceCell::new(),
            roots: Vec::new(), read: Box::new(|path| fs::read_to_string(path).ok()),
        }
    }

    pub fn set(&mut self, path: PathBuf, text: String) {
        self.open.remove(&path);
        let index = FileIndex::new(&path, &Document::parse(text));
        self.index.insert(path, index);
        self.declarations.take();
    }

    pub fn set_open(&mut self, path: PathBuf, text: String, version: i32) {
        let mut document = Document::parse(text);
        document.version = Some(version);
        self.index.insert(path.clone(), FileIndex::new(&path, &document));
        self.declarations.take();
        self.open.insert(path, Arc::new(document));
    }

    pub fn close(&mut self, path: PathBuf) {
        self.open.remove(&path);
        match (self.read)(&path) {
            Some(text) => {
                if !self.matches_index(&path, &text) {
                    self.set(path, text);
                }
            }
            None => {
                self.index.remove(&path);
                self.declarations.take();
            }
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// Closed documents are parsed only for the request that needs their tree.
    pub fn document(&self, path: &Path) -> Option<Arc<Document>> {
        if let Some(document) = self.open.get(path) {
            return Some(Arc::clone(document));
        }
        let expected = self.index.get(path)?.fingerprint;
        let text = (self.read)(path)?;
        (fingerprint(&text) == expected).then(|| Arc::new(Document::parse(text)))
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.index.contains_key(path)
    }

    pub fn open_version(&self, path: &Path) -> Option<i32> {
        self.open.get(path).and_then(|document| document.version)
    }

    /// Whether a closed file still holds the text it was indexed from.
    pub fn unchanged_on_disk(&self, path: &Path) -> bool {
        (self.read)(path).is_some_and(|text| self.matches_index(path, &text))
    }

    fn matches_index(&self, path: &Path, text: &str) -> bool {
        self.index.get(path).is_some_and(|file| file.fingerprint == fingerprint(text))
    }

    /// Avoid parsing files without either name. Rename also verifies the index
    /// for those files because their declarations can affect name resolution.
    fn with_document_containing<R>(
        &self, path: &Path, name: &str, replacement: Option<&str>, f: impl FnOnce(&Document) -> R,
    ) -> Result<Option<R>, &'static str> {
        let indexed = &self.index[path];
        let contains = |text: &str| {
            let has_name = |name| {
                // In a recovered syntax tree the parser can split malformed tokens.
                if indexed.has_syntax_errors {
                    text.contains(name)
                } else {
                    contains_identifier(text, name)
                }
            };
            has_name(name) || replacement.is_some_and(has_name)
        };
        if let Some(document) = self.open.get(path) {
            return Ok(contains(&document.text).then(|| f(document)));
        }
        let text = (self.read)(path).ok_or("A closed workspace file could not be read. Restore access and retry the rename.")?;
        let has_name = contains(&text);
        if (has_name || replacement.is_some()) && indexed.fingerprint != fingerprint(&text) {
            return Err("A closed workspace file changed on disk. Open it and retry the rename.");
        }
        Ok(has_name.then(|| f(&Document::parse(text))))
    }

    pub(crate) fn start_scan(
        &mut self,
        roots: Vec<PathBuf>,
        scan: impl FnOnce(Vec<PathBuf>, &AtomicBool) -> WorkspaceIndex + Send + 'static,
    ) -> Option<StartupScan> {
        if roots.is_empty() {
            return None;
        }
        self.roots = roots.clone();
        let (output, result) = crossbeam_channel::bounded(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        thread::spawn(move || {
            let index = scan(roots, &worker_cancelled);
            let _ = output.send(index);
        });
        Some(StartupScan { result, cancelled })
    }

    pub(crate) fn finish_scan(&mut self, index: WorkspaceIndex, touched: &HashSet<PathBuf>) {
        // The disk scan may have read earlier versions of files the editor touched.
        self.index.extend(index.files.into_iter().filter(|(path, _)| !touched.contains(path)));
        self.declarations.take();
        for root in &self.roots {
            let files = self.index.keys().filter(|path| path.starts_with(root)).count();
            eprintln!("indexed {} ({files} files)", root.display());
        }
    }

    /// Loads every `.blood` file under `root`, skipping hidden folders and build output.
    #[cfg(test)]
    pub fn load_dir(&mut self, root: &Path) {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        self.roots.push(root.clone());
        let index = WorkspaceIndex::scan(vec![root], &AtomicBool::new(false));
        self.finish_scan(index, &HashSet::new());
    }

    #[cfg(test)]
    fn load_dir_including_hidden(&mut self, root: &Path) {
        let mut index = WorkspaceIndex::default();
        index.scan_dir(root, true, &AtomicBool::new(false));
        self.finish_scan(index, &HashSet::new());
    }

    /// Where the name at `offset` in `path` is declared.
    pub fn definition(&self, path: &Path, offset: usize) -> Vec<Target> {
        self.definitions_with_trait_origins(path, offset).0
    }

    /// Resolve a direct call reported by the compiler to a unique declaration.
    pub(crate) fn call_at(&self, path: &Path, offset: usize) -> Option<(Target, std::ops::Range<usize>)> {
        let document = &*self.document(path)?;
        let mut node = document.tree.root_node().descendant_for_byte_range(offset, offset + 1)?;
        loop {
            let call = match node.kind() {
                "call_expr" | "generic_call_expr" | "call_block_expr" => Some(node),
                "question_expr" => node.named_child(0).filter(|child| {
                    matches!(child.kind(), "call_expr" | "generic_call_expr" | "call_block_expr")
                }),
                "block" | "fn_item" => return None,
                _ => None,
            };
            if let Some(call) = call {
                let callee = *dotted_names(call.child_by_field_name("function")?)?.last()?;
                let resolved = self.definition(path, callee.start_byte());
                let [target] = resolved.as_slice() else { return None; };
                return Some((target.clone(), call.byte_range()));
            }
            node = node.parent()?;
        }
    }

    pub fn definitions_with_trait_origins(&self, path: &Path, offset: usize) -> (Vec<Target>, Option<[Target; 2]>) {
        let Some(document) = self.document(path) else { return (vec![], None) };
        let document = document.as_ref();
        let Some(node) = name_at(document, offset) else { return (vec![], None) };
        let declarations = self.declarations();
        let targets = self.resolve(declarations, path, document, node);
        let origin = match targets.as_slice() {
            [target] => declarations.iter().find(|item| item.target == *target)
                .and_then(|item| item.trait_origins.as_deref().cloned()),
            _ => None,
        };
        (targets, origin)
    }

    /// Where the effective type of the name at `offset` is declared.
    pub fn type_definition(&self, path: &Path, offset: usize) -> Vec<Target> {
        let Some(document) = self.document(path) else { return vec![] };
        let document = document.as_ref();
        let Some(node) = name_at(document, offset) else { return vec![] };
        let declarations = self.declarations();
        let resolved = self.resolve(declarations, path, document, node);
        let names = qualified_names(node);
        let receiver = if names.len() > 1 && is_value_name(names[0]) {
            let first = names[0];
            let fields: Vec<_> = names[1..names.len() - 1].iter()
                .map(|name| strip_raw(document.text_of(*name))).collect();
            find_local(document, first, strip_raw(document.text_of(first)))
                .and_then(|binding| self.local_member_receiver(document, binding, &fields, declarations))
        } else {
            None
        };
        let mut found = Vec::new();
        for target in resolved {
            let declaration = declarations.iter().find(|declaration| declaration.target == target);
            if let Some(declaration) = declaration
                && matches!(declaration.kind, Kind::Struct | Kind::Enum | Kind::Trait | Kind::Service | Kind::Layer)
            {
                if !found.contains(&declaration.target) {
                    found.push(declaration.target.clone());
                }
                continue;
            }

            let type_text = if let (Some(field), Some(receiver)) =
                (declaration.filter(|d| d.kind == Kind::Field), receiver.as_deref())
            {
                self.member_value_type(declarations, receiver, field)
            } else {
                declaration.and_then(|declaration| declaration.value_type.clone()).or_else(|| {
                    let home = &*self.document(&target.path)?;
                    let binding = name_at(home, target.start)?;
                    binding_type(home, binding).or_else(|| value_type(home, binding, declarations))
                })
            };
            let Some(type_name) = type_text.as_deref().and_then(type_path_head) else { continue };
            for type_declaration in declarations.iter().filter(|declaration| {
                matches_type_path(type_name, &declaration.name, declaration.namespace.as_deref())
                    && matches!(declaration.kind, Kind::Struct | Kind::Enum | Kind::Trait | Kind::Service | Kind::Layer)
            }) {
                if !found.contains(&type_declaration.target) {
                    found.push(type_declaration.target.clone());
                }
            }
        }
        found
    }

    /// Implementations of the trait, service, operation, or concrete type at `offset`.
    pub fn implementations(&self, path: &Path, offset: usize) -> Vec<Target> {
        let Some(document) = self.document(path) else { return vec![] };
        let document = document.as_ref();
        let Some(node) = name_at(document, offset) else { return vec![] };
        let declarations = self.declarations();
        let resolved = self.resolve(declarations, path, document, node);
        let mut queries = Vec::new();
        for target in resolved {
            let Some(declaration) = declarations.iter().find(|declaration| declaration.target == target) else { continue };
            let owner_kind = declaration.owner.as_deref().and_then(|owner| {
                declarations.iter().find(|candidate| candidate.owner.is_none() && candidate.name == owner).map(|candidate| candidate.kind)
            });
            match declaration.kind {
                Kind::Trait => queries.push(("trait", declaration.name.as_str(), None)),
                Kind::Service => queries.push(("service", declaration.name.as_str(), None)),
                Kind::Method | Kind::Constant if owner_kind == Some(Kind::Trait) => {
                    queries.push(("trait", declaration.owner.as_deref().unwrap(), Some(declaration.name.as_str())));
                }
                Kind::Method if owner_kind == Some(Kind::Service) => {
                    queries.push(("service", declaration.owner.as_deref().unwrap(), Some(declaration.name.as_str())));
                }
                Kind::Struct | Kind::Enum => queries.push(("type", declaration.name.as_str(), None)),
                _ => {}
            }
        }

        let mut found = Vec::new();
        for (other_path, file) in &self.index {
            if !file.has_implementations {
                continue;
            }
            let Some(other) = self.document(other_path) else { continue };
            let other = other.as_ref();
            for item in named_children(other.tree.root_node()) {
                match item.kind() {
                    "impl_item" => {
                        let (Some(trait_path), Some(implemented_type)) =
                            (item.child_by_field_name("trait"), item.child_by_field_name("type")) else { continue };
                        let Some(trait_name) = type_path_name(trait_path) else { continue };
                        let Some(type_name) = nominal_type_name(implemented_type) else { continue };
                        for (kind, name, member) in &queries {
                            let target_node = match *kind {
                                "trait" if other.text_of(trait_name) == *name => member
                                    .and_then(|member| implementation_member(other, item, member))
                                    .or((member.is_none()).then_some(type_name)),
                                "type" if other.text_of(type_name) == *name => Some(trait_name),
                                _ => None,
                            };
                            if let Some(target_node) = target_node {
                                let candidate = target(other_path, other, target_node);
                                if !found.contains(&candidate) {
                                    found.push(candidate);
                                }
                            }
                        }
                    }
                    "layer_item" => {
                        let Some(layer_name) = declaration_names(item).last().copied() else { continue };
                        let services: Vec<Node> = item.children_by_field_name("service", &mut item.walk()).collect();
                        for service in services {
                            let Some(service_name) = type_path_name(service) else { continue };
                            for (kind, name, member) in &queries {
                                if *kind != "service" || other.text_of(service_name) != *name {
                                    continue;
                                }
                                let target_node = member
                                    .and_then(|member| implementation_member(other, item, member))
                                    .or((member.is_none()).then_some(layer_name));
                                if let Some(target_node) = target_node {
                                    let candidate = target(other_path, other, target_node);
                                    if !found.contains(&candidate) {
                                        found.push(candidate);
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        found
    }

    /// Every use of the name at `offset` in `path`: each name in the workspace that resolves to
    /// the same declaration, and the declaration itself when `include_declaration` is set.
    pub fn references(&self, path: &Path, offset: usize, include_declaration: bool) -> Vec<Target> {
        self.find_uses(path, offset, include_declaration, UseScope::Workspace).unwrap_or_default()
    }

    /// The uses of the name at `offset` within `path` itself, its declaration included, for an
    /// editor to highlight as the cursor moves.
    pub fn highlights(&self, path: &Path, offset: usize) -> Vec<Target> {
        self.find_uses(path, offset, true, UseScope::Document).unwrap_or_default()
    }

    fn find_uses(&self, path: &Path, offset: usize, include_declaration: bool, scope: UseScope<'_>)
        -> Result<Vec<Target>, &'static str> {
        let replacement = match scope {
            UseScope::Rename(name) => Some(name),
            _ => None,
        };
        let document = &*self.document(path).ok_or("Could not read the indexed file.")?;
        let Some(node) = name_at(document, offset) else { return Ok(vec![]) };
        let declarations = self.declarations();
        let targets = self.resolve(declarations, path, document, node);
        if targets.is_empty() {
            return Ok(vec![]);
        }
        let name = strip_raw(document.text_of(node));
        let mut found = Vec::new();
        let mut uses_in = |other_path: &Path, other: &Document| {
            let mut stack = vec![other.tree.root_node()];
            while let Some(candidate) = stack.pop() {
                let mut cursor = candidate.walk();
                stack.extend(candidate.named_children(&mut cursor));
                if !is_name(candidate) {
                    continue;
                }
                let candidate_name = strip_raw(other.text_of(candidate));
                if replacement == Some(candidate_name) {
                    return Err("The proposed name already occurs in this workspace.");
                }
                if candidate_name != name {
                    continue;
                }
                let here = target(other_path, other, candidate);
                let is_declaration = targets.contains(&here);
                if is_declaration && !include_declaration {
                    continue;
                }
                if is_declaration || self.resolve(declarations, other_path, other, candidate).iter().any(|t| targets.contains(t)) {
                    found.push(here);
                }
            }
            Ok(())
        };
        uses_in(path, document)?;
        if !matches!(scope, UseScope::Document) {
            for other_path in self.index.keys().filter(|other| *other != path) {
                match self.with_document_containing(other_path, name, replacement, |other| uses_in(other_path, other)) {
                    Ok(Some(result)) => result?,
                    Err(error) if replacement.is_some() => return Err(error),
                    _ => {}
                }
            }
        }
        Ok(found)
    }

    /// Returns the name at the cursor and its unique, supported declaration.
    fn rename_symbol(&self, path: &Path, offset: usize) -> Option<(Target, Target, RenameStyle, bool, bool)> {
        let document = &*self.document(path)?;
        let node = name_at(document, offset)?;
        if node.kind() != "identifier" || document.tree.root_node().has_error() {
            return None;
        }
        let declarations = self.declarations();
        let resolved = self.resolve(declarations, path, document, node);
        let [declaration] = resolved.as_slice() else { return None };
        let home = &*self.document(&declaration.path)?;
        let binding = name_at(home, declaration.start)?;
        let owner = binding_owner(binding).or_else(|| binding.parent())?;
        let support = match owner.kind() {
            "fn_item" if owner.parent().is_some_and(|item| item.kind() == "source_file")
                && declaration_names(owner).len() == 1 => Some((RenameStyle::Lower, false, false)),
            "fn_item" if owner.parent().is_some_and(|item| matches!(item.kind(), "trait_item" | "service_item")) => {
                Some((RenameStyle::Lower, true, true))
            }
            "parameter" | "closure_parameter" | "loop_state" => Some((RenameStyle::Lower, false, false)),
            "let_statement" if shorthand_destructuring_binding(binding, owner) => {
                Some((RenameStyle::Lower, true, false))
            }
            "let_statement" => owner.child_by_field_name("pattern")
                .and_then(dotted_names).is_some_and(|names| names == [binding])
                .then_some((RenameStyle::Lower, false, false)),
            "struct_item" | "enum_item" | "trait_item" | "service_item" | "layer_item" | "variant" => {
                Some((RenameStyle::Upper, true, false))
            }
            "field" => Some((RenameStyle::Lower, true, false)),
            "const_item" if owner.parent().is_some_and(|item| item.kind() == "source_file") => {
                Some((RenameStyle::Any, true, false))
            }
            _ => None,
        };
        support.map(|(style, requires_compiler, rename_implementations)| {
            (target(path, document, node), declaration.clone(), style, requires_compiler, rename_implementations)
        })
    }

    pub fn prepare_rename(&self, path: &Path, offset: usize) -> Option<Target> {
        self.rename_symbol(path, offset).map(|(selection, _, _, _, _)| selection)
    }

    pub fn rename(&self, path: &Path, offset: usize, new_name: &str) -> Result<RenameResult, &'static str> {
        let (selection, declaration, style, requires_compiler, rename_implementations) = self.rename_symbol(path, offset)
            .ok_or("Choose a uniquely resolved local, function, type, constant, trait, service, layer, or operation.")?;
        let mut chars = new_name.bytes();
        let valid_start = chars.next().is_some_and(|c| match style {
            RenameStyle::Lower => c.is_ascii_lowercase(),
            RenameStyle::Upper => c.is_ascii_uppercase(),
            RenameStyle::Any => c.is_ascii_alphabetic(),
        });
        if !valid_start
            || !chars.all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return Err(match style {
                RenameStyle::Lower => "Enter a Blood identifier beginning with a lowercase letter.",
                RenameStyle::Upper => "Enter a Blood type name beginning with an uppercase letter.",
                RenameStyle::Any => "Enter a Blood identifier beginning with a letter.",
            });
        }
        let probe_text = match style {
            RenameStyle::Lower => format!("fn {new_name}() {{ let {new_name} = 0; {new_name} }}"),
            RenameStyle::Upper => format!("struct {new_name} {{}}\nfn consume(x: {new_name}) -> {new_name} {{ x }}"),
            RenameStyle::Any => format!("const {new_name}: u64 = 0u64\nfn use_name() -> u64 {{ {new_name} }}"),
        };
        let probe = Document::parse(probe_text);
        let example = probe.tree.root_node();
        let mut names = vec![example];
        let mut occurrences = 0;
        while let Some(candidate) = names.pop() {
            if is_name(candidate) && probe.text_of(candidate) == new_name {
                occurrences += 1;
            }
            names.extend(candidate.named_children(&mut candidate.walk()));
        }
        if example.has_error()
            || occurrences < 2
        {
            return Err("The proposed name is reserved in Blood.");
        }
        let selected_document = self.document(path).ok_or("The selected file changed on disk. Open it and retry the rename.")?;
        if selected_document.text[selection.start..selection.end] == *new_name {
            return Ok(RenameResult { edits: vec![], requires_compiler: false, requires_blood_0_0_26: false });
        }

        let declarations = self.declarations();
        let field = declarations.iter().find(|item| item.target == declaration && item.kind == Kind::Field);
        let mut affected = self.find_uses(path, offset, true, UseScope::Rename(new_name))?;
        let pattern_labels = if let Some(field) = field {
            self.shorthand_pattern_labels(declarations, field)?
        } else {
            vec![]
        };
        for label in &pattern_labels {
            if !affected.contains(label) {
                affected.push(label.clone());
            }
        }
        let implementation_declarations = if rename_implementations {
            self.implementations(path, offset)
        } else {
            vec![]
        };
        for implementation in &implementation_declarations {
            if !affected.contains(implementation) {
                affected.push(implementation.clone());
            }
        }
        if !affected.contains(&declaration) || !affected.contains(&selection) {
            return Err("Could not verify every rename location.");
        }
        let function = declarations.iter().find(|item| item.target == declaration && item.kind == Kind::Function);
        let home = &*self.document(&declaration.path).ok_or("Could not read the indexed declaration.")?;
        let binding = name_at(home, declaration.start).ok_or("Could not verify the rename declaration.")?;
        let requires_blood_0_0_26 = home.text_of(binding).starts_with(|c: char| c.is_ascii_uppercase())
            && binding_owner(binding).is_some_and(|owner| shorthand_destructuring_binding(binding, owner));
        let mut edits_by_file: HashMap<PathBuf, Vec<Target>> = HashMap::new();
        for edit in affected {
            edits_by_file.entry(edit.path.clone()).or_default().push(edit);
        }
        let mut edits = Vec::new();
        for (file, targets) in edits_by_file {
            let document = &*self.document(&file).ok_or("An affected file changed on disk. Open it and retry the rename.")?;
            for edit in targets {
                let node = name_at(document, edit.start).ok_or("Could not verify a rename location.")?;
                if implementation_declarations.contains(&edit) {
                    if document.tree.root_node().has_error() || node.kind() != "identifier" {
                        return Err("An implementation member needs a manual edit.");
                    }
                    edits.push(SourceEdit { target: edit, replacement: new_name.to_string() });
                    continue;
                }
                let resolved_here = if pattern_labels.contains(&edit) {
                    initializer_fields(document, node, declarations)
                } else {
                    self.resolve(declarations, &edit.path, document, node)
                };
                let shorthand = shorthand_field(node).is_some();
                let unsafe_role = node.parent().is_some_and(|parent| {
                    matches!(parent.kind(), "argument" | "type_segment")
                        || parent.kind() == "field_initializer" && !shorthand
                });
                let verified_shorthand = shorthand && resolved_here.len() <= 2 && resolved_here.contains(&declaration);
                if document.tree.root_node().has_error() || node.kind() != "identifier"
                    || !requires_compiler && unsafe_role
                    || resolved_here != [declaration.clone()] && !verified_shorthand
                {
                    return Err("An affected use is ambiguous or needs a manual edit.");
                }
                if edit != declaration && let Some(function) = function {
                    let names = qualified_names(node);
                    let namespace = if names.len() > 1 {
                        Some(names[..names.len() - 1].iter().map(|name| document.text_of(*name)).collect::<Vec<_>>().join("."))
                    } else {
                        document_namespace(document)
                    };
                    if namespace != function.namespace {
                        return Err("An affected use could not be verified in its namespace.");
                    }
                }
                let replacement = if shorthand {
                    let old_name = strip_raw(document.text_of(node));
                    if field.is_some() { format!("{new_name}: {old_name}") } else { format!("{old_name}: {new_name}") }
                } else {
                    new_name.to_string()
                };
                edits.push(SourceEdit { target: edit, replacement });
            }
        }
        let requires_compiler = requires_compiler || edits.iter().any(|edit| edit.replacement != new_name);
        Ok(RenameResult { edits, requires_compiler, requires_blood_0_0_26 })
    }

    /// A shorthand pattern token declares a local, so ordinary references
    /// resolve to the binding. A field rename also needs the token's label.
    fn shorthand_pattern_labels(&self, declarations: &[Declaration], field: &Declaration) -> Result<Vec<Target>, &'static str> {
        let mut labels = Vec::new();
        for path in self.index.keys() {
            self.with_document_containing(path, &field.name, Some(&field.name), |document| {
                let mut nodes = vec![document.tree.root_node()];
                while let Some(node) = nodes.pop() {
                    nodes.extend(node.named_children(&mut node.walk()));
                    if !is_name(node) || strip_raw(document.text_of(node)) != field.name {
                        continue;
                    }
                    if let Some((_, variant)) = field.owner.as_deref().and_then(|owner| owner.rsplit_once('.'))
                        && let Some((subject, implicit)) = labeled_construct(node).and_then(implicit_match_pattern)
                        && strip_raw(document.text_of(implicit)) == variant
                        && match_subject_enum(document, subject, declarations).is_none()
                    {
                        return Err("An inferred variant pattern's enum could not be resolved.");
                    }
                    if shorthand_field(node).is_none() || pattern_owner(node).is_none() {
                        continue;
                    }
                    let fields = initializer_fields(document, node, declarations);
                    if !fields.contains(&field.target) {
                        continue;
                    }
                    if fields.len() != 1 {
                        return Err("A shorthand pattern field could not be resolved uniquely.");
                    }
                    if field.name.starts_with(|c: char| c.is_ascii_uppercase()) {
                        return Err("Expanding this uppercase shorthand could change the pattern. Rename its local binding first.");
                    }
                    labels.push(target(path, document, node));
                }
                Ok(())
            })?.transpose()?;
        }
        Ok(labels)
    }

    pub fn validation_root(&self, path: &Path) -> Option<&Path> {
        self.roots.iter().filter(|root| path.starts_with(root)).max_by_key(|root| root.components().count()).map(PathBuf::as_path)
    }

    pub fn snapshot(&self, root: &Path, edits: &[SourceEdit]) -> WorkspaceSnapshot {
        let files = self.index.iter().filter(|(path, _)| path.starts_with(root)).map(|(path, index)| {
            let source = match self.open.get(path) {
                Some(document) => SnapshotSource::Open(Arc::clone(document)),
                None => SnapshotSource::Closed(index.fingerprint),
            };
            (path.clone(), source)
        }).collect();
        WorkspaceSnapshot { files, edits: edits.to_vec() }
    }

    pub fn document_with_edits(&self, path: &Path, edits: &[SourceEdit]) -> Option<String> {
        let text = if let Some(document) = self.open.get(path) {
            document.text.clone()
        } else {
            let text = (self.read)(path)?;
            if !self.matches_index(path, &text) {
                return None;
            }
            text
        };
        Some(apply_edits(path, text, edits))
    }

    pub fn can_edit_from(&self, from: &Path, destination: &Path) -> bool {
        let (Ok(from), Ok(destination)) = (from.canonicalize(), destination.canonicalize()) else {
            return false;
        };
        if let Some(root) = self.roots.iter().filter(|root| from.starts_with(root)).max_by_key(|root| root.components().count()) {
            destination.starts_with(root)
        } else {
            from == destination
        }
    }

    /// Names to suggest at `offset`: locals and workspace declarations, or members after a dot.
    pub fn completions(&self, path: &Path, offset: usize) -> Vec<Completion> {
        let Some(document) = self.document(path) else { return vec![] };
        let document = document.as_ref();
        let text = &document.text;
        let start = completion_word_start(text, offset);
        if text[..start].ends_with('.') {
            return self.member_completions(document, start - 1);
        }
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let root = document.tree.root_node();
        // The word being typed, or the smallest node around the cursor when nothing is typed yet.
        if let Some(node) = root.descendant_for_byte_range(start, offset) {
            for binding in visible_locals(node, start) {
                let label = strip_raw(document.text_of(binding)).to_string();
                if label != "_" && seen.insert(label.clone()) {
                    out.push(Completion { label, kind: Kind::Variable, detail: binding_type(document, binding),
                        documentation: None, origin: None });
                }
            }
        }
        for declaration in self.declarations() {
            if declaration.owner.is_none() && seen.insert(declaration.name.clone()) {
                out.push(Completion { label: declaration.name.clone(), kind: declaration.kind, detail: declaration.detail.clone(),
                    documentation: None, origin: None });
            }
        }
        out
    }

    /// Suggestions after the `.` at `dot`, from what the path before it names: a local's type, a
    /// type's members, or a namespace's declarations.
    fn member_completions(&self, document: &Document, dot: usize) -> Vec<Completion> {
        let (start, segments) = member_path(document, dot);
        let declarations = self.declarations();
        let Some((first, rest)) = segments.split_first() else {
            return leading_dot_completions(document, dot, declarations);
        };
        if let Some(binding) = member_binding(document, start, first) {
            let Some(receiver) = self.local_member_receiver(document, binding, rest, declarations) else {
                return vec![];
            };
            return self.completions_of_type(declarations, &receiver);
        }

        let last = segments.last().expect("a path has a segment");
        if last.starts_with(|c: char| c.is_ascii_uppercase()) {
            // A type, enum or service: its methods, variants or operations.
            return declarations
                .iter()
                .filter(|d| d.owner.as_deref() == Some(*last) && !matches!(d.kind, Kind::Field | Kind::ImplMethod))
                .map(as_completion)
                .collect();
        }
        // A namespace such as `ps` or `regex.ucd`.
        let namespace = segments.join(".");
        declarations
            .iter()
            .filter(|d| d.owner.is_none() && d.namespace.as_deref() == Some(namespace.as_str()))
            .map(as_completion)
            .collect()
    }

    pub fn completion_type_probe(&self, path: &Path, offset: usize) -> Option<TypeProbe> {
        let document = &*self.document(path)?;
        if document.text.contains(crate::type_probe::HOLE) {
            return None;
        }
        let start = completion_word_start(&document.text, offset);
        let dot = document.text[..start].strip_suffix('.')?.len();
        let (first_start, names) = member_path(document, dot);
        let binding = member_binding(document, first_start, names.first()?)?;
        let mut probe = self.binding_type_probe(path, document, binding, self.declarations(), crate::type_probe::HOLE.to_string())?;
        // A bare dot is a syntax error before Blood can type-check the initializer.
        // Finish the member in the temporary document with an unknown name.
        if offset == start && !document.text.as_bytes().get(start)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            probe.edits.push(SourceEdit {
                target: Target::new(path, document, start, start),
                replacement: "blood_lsp_incomplete_member".to_string(),
            });
        }
        Some(probe)
    }

    pub fn completions_with_receiver_type(&self, path: &Path, offset: usize, ty: &str) -> Vec<Completion> {
        let Some(document) = self.document(path) else { return vec![] };
        let document = document.as_ref();
        let start = completion_word_start(&document.text, offset);
        let Some(before) = document.text[..start].strip_suffix('.') else { return vec![] };
        let (_, names) = member_path(document, before.len());
        let Some((_, fields)) = names.split_first() else { return vec![] };
        let declarations = self.declarations();
        self.member_receiver(ty.to_string(), fields, declarations)
            .map_or_else(Vec::new, |receiver| self.completions_of_type(declarations, &receiver))
    }

    fn completions_of_type(&self, declarations: &[Declaration], receiver: &str) -> Vec<Completion> {
        members_of_type(declarations, receiver).into_iter().map(|member| {
            let mut completion = as_completion(member);
            if member.kind == Kind::Field {
                completion.detail = self.member_value_type(declarations, receiver, member);
            } else if member.kind == Kind::ImplMethod {
                self.describe_trait_completion(member, declarations, &mut completion);
            }
            completion
        }).collect()
    }

    fn describe_trait_completion(&self, member: &Declaration, declarations: &[Declaration], completion: &mut Completion) {
        let Some([trait_target, operation_target]) = member.trait_origins.as_deref() else { return };
        let Some(home) = self.document(&operation_target.path) else { return };
        let home = home.as_ref();
        let Some(name) = name_at(home, operation_target.start) else { return };
        let Some(operation) = name.parent().filter(|node| node.kind() == "fn_item") else { return };
        let Some(params) = operation.child_by_field_name("parameters") else { return };
        let arguments = named_children(params).into_iter()
            .filter(|node| node.kind() == "parameter").skip(1)
            .map(|param| one_line(home.text_of(param))).collect::<Vec<_>>().join(", ");
        let generics = one_line(&home.text[name.end_byte()..params.start_byte()]);
        let suffix = one_line(&home.text[params.end_byte()..operation.end_byte()]);
        let suffix = suffix.trim_end_matches(';').trim_end();
        let mut detail = format!("{}{generics}({arguments})", home.text_of(name));
        if !suffix.is_empty() {
            detail.push(' ');
            detail.push_str(suffix);
        }
        completion.detail = Some(detail);

        let docs = doc_comment(home, operation);
        completion.documentation = if docs.is_empty() {
            self.document(&member.target.path)
                .and_then(|document| name_at(&document, member.target.start)
                    .and_then(|name| name.parent()).map(|item| doc_comment(&document, item)))
                .filter(|docs| !docs.is_empty())
        } else {
            Some(docs)
        };
        completion.origin = declarations.iter().find(|item| item.target == *trait_target).map(|item| {
            match &item.namespace {
                Some(namespace) => format!("{namespace}.{}", item.name),
                None => item.name.clone(),
            }
        });
    }

    /// What the name at `offset` is, as Markdown: its signature or type in a Blood code block,
    /// followed by the doc comment above its declaration.
    pub fn hover(&self, path: &Path, offset: usize) -> Option<String> {
        let document = &*self.document(path)?;
        let node = name_at(document, offset)?;
        let declarations = self.declarations();
        let target = self.resolve(declarations, path, document, node).into_iter().next()?;
        let home = &*self.document(&target.path)?;
        let name = home.tree.root_node().named_descendant_for_byte_range(target.start, target.end)?;
        let (code, item) = describe(home, name, declarations)?;
        let docs = doc_comment(home, item);
        let mut text = format!("```blood\n{code}\n```");
        if !docs.is_empty() {
            text.push_str("\n\n");
            text.push_str(&docs);
        }
        Some(text)
    }

    pub fn hover_type_probe(&self, path: &Path, offset: usize) -> Option<TypeProbe> {
        let document = &*self.document(path)?;
        if document.text.contains(crate::type_probe::HOLE) {
            return None;
        }
        let name = name_at(document, offset)?;
        let declarations = self.declarations();
        let binding = self.resolve(declarations, path, document, name).into_iter().next()?;
        if binding.path != path {
            return None;
        }
        self.binding_type_probe(path, document, name_at(document, binding.start)?, declarations, crate::type_probe::HOLE.to_string())
    }

    fn binding_type_probe(&self, path: &Path, document: &Document, binding: Node,
        declarations: &[Declaration], hole: String) -> Option<TypeProbe> {
        let statement = binding_owner(binding)?;
        if statement.kind() != "let_statement"
            || statement.child_by_field_name("pattern")?.byte_range() != binding.byte_range()
            || statement.child_by_field_name("type").is_some()
        {
            return None;
        }
        let value = statement.child_by_field_name("value").filter(|node| !node.has_error())?;
        if value_type(document, binding, declarations).is_some() {
            let function = called_function(document, unwrap_value(value)?, declarations)?;
            if !function.generic_function {
                return None;
            }
        }
        Some(TypeProbe {
            binding: target(path, document, binding),
            // Insert around the value so that probes in nested bindings can
            // share a compiler check without overlapping replacements.
            edits: vec![
                SourceEdit {
                    target: Target::new(path, document, value.start_byte(), value.start_byte()),
                    replacement: "if true { ".to_string(),
                },
                SourceEdit {
                    target: Target::new(path, document, value.end_byte(), value.end_byte()),
                    replacement: format!(" }} else {{ ${hole} }}"),
                },
            ],
            hole,
        })
    }

    pub fn inlay_type_probes(&self, path: &Path, document: &Document, start: usize, end: usize,
        inferred: &HashMap<Target, String>) -> Vec<TypeProbe> {
        if document.text.contains(crate::type_probe::HOLE) {
            return vec![];
        }
        let declarations = self.declarations();
        inlay_bindings(document, start, end).into_iter().enumerate().filter_map(|(index, name)| {
            if document.text_of(name) == "_" || inferred.contains_key(&target(path, document, name)) {
                return None;
            }
            let hole = format!("{}_{index}", crate::type_probe::HOLE);
            self.binding_type_probe(path, document, name, declarations, hole)
        }).collect()
    }

    /// Inferred types for simple, unannotated `let` bindings in the requested byte range.
    pub fn type_hints(&self, path: &Path, document: &Document, start: usize, end: usize,
        inferred: &HashMap<Target, String>) -> Vec<TypeHint> {
        let declarations = self.declarations();
        inlay_bindings(document, start, end).into_iter().filter_map(|name| {
            let ty = if inferred.is_empty() {
                None
            } else {
                inferred.get(&target(path, document, name)).cloned()
            }.or_else(|| type_of_let(document, name, declarations))?;
            Some(TypeHint { offset: name.end_byte(), label: format!(": {ty}") })
        }).collect()
    }

    /// The signature of the call surrounding `offset` and its active argument.
    pub fn signature_help(&self, path: &Path, offset: usize) -> Option<CallSignature> {
        let document = &*self.document(path)?;
        let root = document.tree.root_node();
        let at = offset.min(document.text.len());
        let mut node = root.descendant_for_byte_range(at.saturating_sub(1), at)?;
        while !matches!(node.kind(), "call_expr" | "generic_call_expr") {
            node = node.parent()?;
        }
        let function = node.child_by_field_name("function")?;
        if at < function.end_byte() {
            return None;
        }
        let name = dotted_names(function)?.pop()?;
        let declarations = self.declarations();
        let target = self.resolve(declarations, path, document, name).into_iter().next()?;
        let home = &*self.document(&target.path)?;
        let declared_name = name_at(home, target.start)?;
        let item = binding_owner(declared_name).or_else(|| declared_name.parent())?;
        if item.kind() != "fn_item" {
            return None;
        }
        let params = item.child_by_field_name("parameters")
            .or_else(|| named_children(item).into_iter().find(|child| child.kind() == "parameters"))?;
        let parameters: Vec<String> = named_children(params).into_iter()
            .filter(|parameter| parameter.kind() == "parameter")
            .map(|parameter| one_line(home.text_of(parameter)))
            .collect();
        let arguments: Vec<Node> = named_children(node).into_iter()
            .filter(|argument| argument.kind() == "argument")
            .collect();
        let active = arguments.iter().take_while(|argument| argument.end_byte() < at).count();
        let active_parameter = active.min(parameters.len().saturating_sub(1)) as u32;
        let docs = doc_comment(home, item);
        Some(CallSignature {
            label: signature(home, item),
            parameters,
            documentation: (!docs.is_empty()).then_some(docs),
            active_parameter,
        })
    }

    fn resolve(&self, declarations: &[Declaration], path: &Path, document: &Document, node: Node) -> Vec<Target> {
        let name = strip_raw(document.text_of(node));

        if is_declaration_name(document, node) {
            return vec![target(path, document, node)];
        }
        let fields = initializer_fields(document, node, declarations);
        if !fields.is_empty() {
            if node.parent().is_some_and(|initializer| initializer.child_by_field_name("value").is_none())
                && let Some(local) = find_local(document, node, name)
            {
                let mut resolved = vec![target(path, document, local)];
                resolved.extend(fields);
                return resolved;
            }
            return fields;
        }
        if is_value_name(node) {
            if let Some(local) = find_local(document, node, name) {
                return vec![target(path, document, local)];
            }
        }

        let names = qualified_names(node);
        let segments: Vec<_> = names.iter().map(|name| strip_raw(document.text_of(*name))).collect();
        // A member of a local value, such as `vm.heap.objs`, is found through the value's type.
        if segments.len() > 1 {
            if let Some(binding) = is_value_name(names[0]).then(|| find_local(document, names[0], segments[0])).flatten() {
                let (last, middle) = segments[1..].split_last().expect("a member has a name");
                let Some(receiver) = self.local_member_receiver(document, binding, middle, declarations) else {
                    return vec![];
                };
                return members_of_type(declarations, &receiver).into_iter()
                    .filter(|d| d.name == *last)
                    .map(|d| d.target.clone())
                    .collect();
            }
        }
        let (last, prefix) = segments.split_last().expect("a name has a segment");
        let owner = prefix.last();
        let index = self.declaration_index();
        let members: Vec<Target> = match owner {
            Some(owner) => index.named(last)
                .filter(|d| d.owner.as_deref() == Some(*owner) && d.kind != Kind::ImplMethod)
                .map(|d| d.target.clone())
                .collect(),
            None => vec![],
        };
        if !members.is_empty() {
            return members;
        }
        // A plain name, or one reached through a namespace such as `ps.failure`.
        if owner.is_none_or(|o| o.starts_with(|c: char| c.is_ascii_lowercase())) {
            return index.named(last)
                .filter(|d| d.owner.is_none())
                .map(|d| d.target.clone())
                .collect();
        }
        vec![]
    }

    /// Follow a local's type through its fields, retaining explicit type arguments.
    fn local_member_receiver(&self, document: &Document, binding: Node, fields: &[&str], declarations: &[Declaration]) -> Option<String> {
        self.member_receiver(type_of_let(document, binding, declarations)?, fields, declarations)
    }

    fn member_receiver(&self, mut receiver: String, fields: &[&str], declarations: &[Declaration]) -> Option<String> {
        for name in fields {
            let members = members_of_type(declarations, &receiver);
            let mut fields = members.into_iter().filter(|member| member.kind == Kind::Field && member.name == *name);
            let field = fields.next()?;
            if fields.next().is_some() {
                return None;
            }
            receiver = self.member_value_type(declarations, &receiver, field)?;
        }
        Some(receiver)
    }

    /// Substitute a field's bare type parameter with its explicit argument on the receiver.
    fn member_value_type(&self, declarations: &[Declaration], receiver: &str, field: &Declaration) -> Option<String> {
        let written = field.value_type.as_deref()?;
        let Some((_, arguments)) = receiver.split_once('<') else { return Some(written.to_string()) };
        let owner = field.owner.as_deref()?;
        let Some(structure) = declarations.iter().find(|item| {
            item.kind == Kind::Struct && item.name == owner && item.namespace == field.namespace
        }) else { return Some(written.to_string()) };
        let home = &*self.document(&structure.target.path)?;
        let item = name_at(home, structure.target.start)?.parent()?;
        let Some(parameters) = named_children(item).into_iter().find(|child| child.kind() == "type_parameters") else {
            return Some(written.to_string());
        };
        let parameters: Vec<_> = named_children(parameters).into_iter()
            .filter_map(|parameter| parameter.child_by_field_name("name")).collect();
        let Some(index) = parameters.iter().position(|name| home.text_of(*name) == written.trim()) else {
            return Some(written.to_string());
        };
        let arguments = arguments.trim_end().strip_suffix('>')?;
        // Only substitute flat lists of named types. Nested applications and
        // compound arguments need structured substitution to preserve meaning.
        let arguments: Vec<_> = arguments.split([',', '\n'])
            .map(str::trim).filter(|argument| !argument.is_empty()).collect();
        if arguments.len() != parameters.len() || !arguments.iter().all(|argument| is_simple_type_path(argument)) {
            return None;
        }
        Some(arguments[index].to_string())
    }

    pub(crate) fn document_declarations(&self, path: &Path) -> &[Declaration] {
        self.index.get(path).map_or(&[], |file| &file.declarations)
    }

    pub(crate) fn declarations(&self) -> &[Declaration] {
        &self.declaration_index().items
    }

    fn declaration_index(&self) -> &DeclarationIndex {
        self.declarations.get_or_init(|| {
            let mut declarations: Vec<_> = self.index.values().flat_map(|file| &file.declarations).cloned().collect();
            let mut nominals: HashMap<&str, Vec<&Declaration>> = HashMap::new();
            let mut operations: HashMap<(&Path, &str), Vec<&Declaration>> = HashMap::new();
            for item in &declarations {
                if matches!(item.kind, Kind::Struct | Kind::Enum | Kind::Trait) {
                    nominals.entry(&item.name).or_default().push(item);
                }
                if item.concrete_trait_operation && let Some(owner) = item.owner.as_deref() {
                    operations.entry((item.target.path.as_path(), owner)).or_default().push(item);
                }
            }
            let mut methods = Vec::new();
            for implementation in self.index.values().flat_map(|file| &file.implementations) {
                let namespace = implementation.namespace.as_deref();
                let Some(receiver) = concrete_nominal(&nominals, &implementation.receiver, namespace, &[Kind::Struct, Kind::Enum]) else { continue };
                let Some(trait_item) = concrete_nominal(&nominals, &implementation.trait_path, namespace, &[Kind::Trait]) else { continue };
                let Some(members) = operations.get(&(trait_item.target.path.as_path(), trait_item.name.as_str())) else { continue };
                for member in members {
                    if let Some(method) = implementation.methods.iter().find(|method| method.name == member.name) {
                        let mut method = method.clone();
                        method.owner = Some(receiver.name.clone());
                        method.namespace = receiver.namespace.clone();
                        method.trait_origins = Some(Box::new([trait_item.target.clone(), member.target.clone()]));
                        methods.push(method);
                    }
                }
            }
            declarations.extend(methods);
            DeclarationIndex { items: declarations, by_name: OnceCell::new() }
        })
    }
}

fn contains_identifier(text: &str, name: &str) -> bool {
    let bytes = text.as_bytes();
    let identifier_byte = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    text.match_indices(name).any(|(start, matched)| {
        let before = start.checked_sub(1).and_then(|index| bytes.get(index));
        let after = bytes.get(start + matched.len());
        !before.is_some_and(identifier_byte) && !after.is_some_and(identifier_byte)
    })
}

impl WorkspaceIndex {
    pub(crate) fn scan(roots: Vec<PathBuf>, cancelled: &AtomicBool) -> Self {
        let mut index = Self::default();
        for root in roots {
            index.scan_dir(&root, false, cancelled);
            if cancelled.load(Ordering::Relaxed) {
                break;
            }
        }
        index
    }

    fn scan_dir(&mut self, root: &Path, hidden: bool, cancelled: &AtomicBool) {
        let mut paths = Vec::new();
        collect_source_paths(root, hidden, cancelled, &mut paths);
        // Limit the number of live syntax trees, even on hosts with many cores.
        let workers = thread::available_parallelism().map_or(1, |count| count.get())
            .min(4).min(paths.len());
        let next = AtomicUsize::new(0);
        thread::scope(|scope| {
            let workers: Vec<_> = (0..workers).map(|_| scope.spawn(|| {
                let mut parser = Document::parser();
                let mut indexed = Vec::new();
                while !cancelled.load(Ordering::Relaxed)
                    && let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    if let Ok(text) = fs::read_to_string(path) {
                        let document = Document::parse_with(&mut parser, text);
                        indexed.push((path.clone(), FileIndex::new(path, &document)));
                    }
                }
                indexed
            })).collect();
            for worker in workers {
                self.files.extend(worker.join().expect("source indexing worker completes"));
            }
        });
    }
}

fn collect_source_paths(root: &Path, hidden: bool, cancelled: &AtomicBool, paths: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        if cancelled.load(Ordering::Relaxed) {
            return;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if (name.starts_with('.') && !hidden) || matches!(name.as_ref(), ".git" | "node_modules" | "target") {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            collect_source_paths(&path, hidden, cancelled, paths);
        } else if name.ends_with(".blood") {
            paths.push(path);
        }
    }
}

/// Source revisions for staging a compiler invocation one file at a time.
pub struct WorkspaceSnapshot {
    files: Vec<(PathBuf, SnapshotSource)>,
    edits: Vec<SourceEdit>,
}

enum SnapshotSource {
    Open(Arc<Document>),
    Closed(u64),
}

impl WorkspaceSnapshot {
    pub fn documents(self) -> impl Iterator<Item = Result<(PathBuf, String), &'static str>> {
        self.files.into_iter().map(move |(path, source)| {
            let text = match source {
                SnapshotSource::Open(document) => document.text.clone(),
                SnapshotSource::Closed(expected) => {
                    let text = fs::read_to_string(&path).map_err(|_| "Could not read an indexed Blood source file.")?;
                    if fingerprint(&text) != expected {
                        return Err("An indexed Blood source changed on disk. Open it and retry.");
                    }
                    text
                }
            };
            let text = apply_edits(&path, text, &self.edits);
            Ok((path, text))
        })
    }
}

fn apply_edits(path: &Path, mut text: String, edits: &[SourceEdit]) -> String {
    let mut replacements: Vec<_> = edits.iter().filter(|edit| edit.target.path == path).collect();
    replacements.sort_by_key(|edit| std::cmp::Reverse(edit.target.start));
    for edit in replacements {
        text.replace_range(edit.target.start..edit.target.end, &edit.replacement);
    }
    text
}

fn index_impl(path: &Path, document: &Document, item: Node, namespace: &Option<String>) -> Option<IndexedImpl> {
    if named_children(item).iter().any(|child| child.kind() == "type_parameters") {
        return None;
    }
    let receiver = document.text_of(item.child_by_field_name("type")?);
    let trait_path = document.text_of(item.child_by_field_name("trait")?);
    if !is_simple_type_path(receiver) || !is_simple_type_path(trait_path) {
        return None;
    }
    let methods = named_children(item).into_iter().filter(|method| {
        method.kind() == "fn_item" && method.child_by_field_name("body").is_some()
    }).filter_map(|method| {
        let name = method.child_by_field_name("name")?;
        Some(Declaration {
            owner: None, name: strip_raw(document.text_of(name)).to_string(), kind: Kind::ImplMethod,
            detail: Some(signature(document, method)), namespace: None,
            value_type: method.child_by_field_name("return").map(|ty| document.text_of(ty).to_string()),
            target: target(path, document, name), trait_origins: None, concrete_trait_operation: false,
            generic_function: false,
        })
    }).collect();
    Some(IndexedImpl {
        receiver: receiver.to_string(), trait_path: trait_path.to_string(), namespace: namespace.clone(), methods,
    })
}

fn target(path: &Path, document: &Document, node: Node) -> Target {
    Target::new(path, document, node.start_byte(), node.end_byte())
}

fn inlay_bindings(document: &Document, start: usize, end: usize) -> Vec<Node<'_>> {
    let mut bindings = Vec::new();
    let mut stack = vec![document.tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.end_byte() <= start || node.start_byte() >= end {
            continue;
        }
        stack.extend(node.named_children(&mut node.walk()));
        if !matches!(node.kind(), "let_statement" | "let_member") || node.child_by_field_name("type").is_some() {
            continue;
        }
        let Some(pattern) = node.child_by_field_name("pattern").or_else(|| node.child_by_field_name("name")) else {
            continue;
        };
        let Some(names) = dotted_names(pattern) else { continue };
        let [name] = names.as_slice() else { continue };
        if name.end_byte() > start && name.start_byte() < end {
            bindings.push(*name);
        }
    }
    bindings.sort_by_key(Node::start_byte);
    bindings
}

fn strip_raw(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// The identifier or type identifier at `offset`, also when the cursor sits just after it.
fn name_at(document: &Document, offset: usize) -> Option<Node<'_>> {
    let root = document.tree.root_node();
    for at in [offset, offset.saturating_sub(1)] {
        if let Some(node) = root.named_descendant_for_byte_range(at, at) {
            if is_name(node) {
                return Some(node);
            }
        }
    }
    None
}

fn field_of<'a>(node: Node<'a>, field: &str) -> Option<Node<'a>> {
    node.parent().and_then(|p| p.child_by_field_name(field)).filter(|n| *n == node)
}

fn is_name(node: Node) -> bool {
    matches!(node.kind(), "identifier" | "raw_identifier")
}

fn named_children(node: Node) -> Vec<Node> {
    node.named_children(&mut node.walk()).collect()
}

fn type_path_name(path: Node) -> Option<Node> {
    let segment = named_children(path).into_iter().filter(|child| child.kind() == "type_segment").last()?;
    named_children(segment).into_iter().find(|child| is_name(*child))
}

fn nominal_type_name(node: Node) -> Option<Node> {
    if node.kind() == "type_path" {
        return type_path_name(node);
    }
    named_children(node).into_iter().find_map(nominal_type_name)
}

fn implementation_member<'a>(document: &'a Document, item: Node<'a>, wanted: &str) -> Option<Node<'a>> {
    named_children(item).into_iter()
        .filter(|member| matches!(member.kind(), "fn_item" | "const_item"))
        .filter_map(|member| declaration_names(member).last().copied())
        .find(|name| strip_raw(document.text_of(*name)) == wanted)
}

/// A bare declaration path has one name field per segment, interleaved with dots.
fn declaration_names(item: Node) -> Vec<Node> {
    item.children_by_field_name("name", &mut item.walk())
        .filter(|node| is_name(*node))
        .collect()
}

const DECLARATIONS: &[&str] = &[
    "fn_item", "struct_item", "enum_item", "trait_item", "variant", "const_item", "service_item",
    "layer_item", "field", "parameter", "closure_parameter", "loop_state", "block_params",
    "let_member",
];

fn is_declaration_name(document: &Document, node: Node) -> bool {
    if document.text_of(node) == "_" {
        return false;
    }
    node.parent().is_some_and(|parent| {
        DECLARATIONS.contains(&parent.kind())
            && if parent.kind() == "block_params" {
                declaration_names(parent).contains(&node)
            } else {
                declaration_names(parent).last() == Some(&node)
            }
    }) || pattern_owner(node).is_some()
}

fn is_value_name(node: Node) -> bool {
    let Some(parent) = node.parent() else { return false };
    match parent.kind() {
        "member_expr" | "applied_member_expr" => field_of(node, "object").is_some(),
        "path_segment" => parent.prev_named_sibling().is_none(),
        "field_initializer" => parent.child_by_field_name("value").is_none(),
        "type_segment" | "attribute" | "argument" | "field" | "implicit_variant" => false,
        _ => true,
    }
}

fn labeled_construct(node: Node) -> Option<Node> {
    let initializer = node.parent().filter(|parent| parent.kind() == "field_initializer")?;
    if initializer.child_by_field_name("name") != Some(node) {
        return None;
    }
    initializer.parent().filter(|parent| parent.kind() == "construct_expr")
}

/// The subject and variant name for a direct `.Variant { ... }` match arm.
fn implicit_match_pattern(construct: Node) -> Option<(Node, Node)> {
    let head = construct.named_child(0).filter(|node| node.kind() == "implicit_variant")?;
    let variant = head.named_child(0).filter(|node| is_name(*node))?;
    let arm = construct.parent().filter(|node| node.kind() == "match_arm")?;
    if arm.child_by_field_name("pattern") != Some(construct) {
        return None;
    }
    let matcher = arm.parent().filter(|node| node.kind() == "match_expr")?;
    Some((matcher.child_by_field_name("value")?, variant))
}

fn match_subject_enum<'a>(document: &Document, subject: Node, declarations: &'a [Declaration]) -> Option<&'a Declaration> {
    let names = dotted_names(subject)?;
    let [name] = names.as_slice() else { return None };
    let binding = find_local(document, *name, strip_raw(document.text_of(*name)))?;
    // A type annotation on a destructuring pattern belongs to the whole
    // pattern, not to the individual names it introduces.
    let owner = binding_owner(binding)?;
    if owner.kind() == "let_statement"
        && !owner.child_by_field_name("pattern").and_then(dotted_names).is_some_and(|names| names == [binding])
    {
        return None;
    }
    let ty = binding_type(document, binding)?;
    unique_enum(&ty, declarations)
}

fn unique_enum<'a>(ty: &str, declarations: &'a [Declaration]) -> Option<&'a Declaration> {
    let path = type_path_head(ty)?;
    let mut types = declarations.iter().filter(|item| {
        matches!(item.kind, Kind::Enum | Kind::Struct)
            && matches_type_path(path, &item.name, item.namespace.as_deref())
    });
    let item = types.next()?;
    (item.kind == Kind::Enum && types.next().is_none()).then_some(item)
}

fn leading_dot_completions(document: &Document, dot: usize, declarations: &[Declaration]) -> Vec<Completion> {
    let Some(token) = document.tree.root_node().descendant_for_byte_range(dot, dot + 1) else {
        return vec![];
    };
    if token.kind() != "." {
        return vec![];
    }
    // A bare dot has no variant node yet. Supply a temporary name so we can
    // inspect the same tree shape used for a partially typed variant.
    let repaired = if token.parent().is_some_and(|parent| parent.kind() == "implicit_variant") {
        None
    } else {
        let mut text = document.text.clone();
        text.insert_str(dot + 1, "BloodLspVariant");
        Some(Document::parse(text))
    };
    let document = repaired.as_ref().unwrap_or(document);
    let Some(enumeration) = expected_variant_enum(document, dot, declarations) else {
        return vec![];
    };
    declarations.iter().filter(|item| {
        item.kind == Kind::EnumMember
            && item.owner.as_deref() == Some(enumeration.name.as_str())
            && item.namespace == enumeration.namespace
            && item.target.path == enumeration.target.path
    }).map(as_completion).collect()
}

fn expected_variant_enum<'a>(document: &Document, dot: usize, declarations: &'a [Declaration]) -> Option<&'a Declaration> {
    let token = document.tree.root_node().descendant_for_byte_range(dot, dot + 1)?;
    let mut expression = token.parent().filter(|node| node.kind() == "implicit_variant")?;
    while let Some(parent) = expression.parent().filter(|node| {
        node.kind() == "primary" || node.kind() == "construct_expr" && node.named_child(0) == Some(expression)
    }) {
        expression = parent;
    }
    let context = expression.parent()?;
    let ty = match context.kind() {
        "let_statement" | "const_item" if field_of(expression, "value").is_some() => {
            context.child_by_field_name("type")
        }
        "match_arm" if field_of(expression, "pattern").is_some() => {
            let matcher = context.parent().filter(|node| node.kind() == "match_expr")?;
            return match_subject_enum(document, matcher.child_by_field_name("value")?, declarations);
        }
        "fn_item" if field_of(expression, "body").is_some() => context.child_by_field_name("return"),
        "statement" if !document.text_of(context).trim_end().ends_with(';') => {
            let body = context.parent().filter(|node| node.kind() == "block")?;
            let tail = named_children(body).into_iter().rev().find(|node| !node.is_extra())?;
            if tail != context {
                return None;
            }
            let function = body.parent().filter(|node| node.kind() == "fn_item" && field_of(body, "body").is_some())?;
            function.child_by_field_name("return")
        }
        "return_expr" => {
            let mut owner = context.parent()?;
            loop {
                match owner.kind() {
                    "fn_item" => break owner.child_by_field_name("return"),
                    "closure" | "call_block_expr" | "quote_expr" | "test_item" | "prop_item" => return None,
                    _ => owner = owner.parent()?,
                }
            }
        }
        _ => None,
    }?;
    unique_enum(document.text_of(ty), declarations)
}

/// The field named by a struct or enum variant constructor or pattern.
fn initializer_fields(document: &Document, node: Node, declarations: &[Declaration]) -> Vec<Target> {
    let Some(construct) = labeled_construct(node) else { return vec![] };
    let field_name = strip_raw(document.text_of(node));
    if let Some((subject, variant)) = implicit_match_pattern(construct) {
        let Some(enumeration) = match_subject_enum(document, subject, declarations) else { return vec![] };
        let owner = format!("{}.{}", enumeration.name, strip_raw(document.text_of(variant)));
        return declarations.iter().filter(|field| {
            field.kind == Kind::Field && field.name == field_name
                && field.owner.as_deref() == Some(owner.as_str())
                && field.namespace == enumeration.namespace
        }).map(|field| field.target.clone()).collect();
    }
    let Some(head) = construct.named_child(0) else { return vec![] };
    let Some(names) = dotted_names(head).or_else(|| {
        (head.kind() == "applied_head").then(|| head.named_child(0)).flatten().and_then(dotted_names)
    }) else { return vec![] };
    let names: Vec<_> = names.iter().map(|node| strip_raw(document.text_of(*node))).collect();
    let Some((owner, prefix)) = names.split_last() else { return vec![] };
    let struct_namespace = prefix.join(".");
    let variant = prefix.split_last().map(|(enum_name, namespace)| {
        (format!("{enum_name}.{owner}"), namespace.join("."))
    });
    let matches_owner = |declaration: &Declaration, owner: &str, namespace: &str| {
        declaration.owner.as_deref() == Some(owner)
            && (namespace.is_empty() || declaration.namespace.as_deref() == Some(namespace))
    };
    declarations.iter()
        .filter(|declaration| declaration.kind == Kind::Field
            && declaration.name == field_name
            && (matches_owner(declaration, owner, &struct_namespace)
                || variant.as_ref().is_some_and(|(owner, namespace)| matches_owner(declaration, owner, namespace))))
        .map(|declaration| declaration.target.clone())
        .collect()
}

/// The names in a path or member chain, in source order. A call breaks the chain.
pub(crate) fn dotted_names(node: Node) -> Option<Vec<Node>> {
    match node.kind() {
        "identifier" | "raw_identifier" => Some(vec![node]),
        "primary" => dotted_names(node.named_child(0)?),
        "path" | "type_path" => named_children(node)
            .into_iter()
            .map(|segment| segment.named_child(0).filter(|name| is_name(*name)))
            .collect(),
        "member_expr" | "applied_member_expr" => {
            let mut parts = dotted_names(node.child_by_field_name("object")?)?;
            parts.push(node.child_by_field_name("property").filter(|name| is_name(*name))?);
            Some(parts)
        }
        _ => None,
    }
}

/// The path prefix through the selected segment, whether parsed as a path or as member access.
fn qualified_names(node: Node) -> Vec<Node> {
    let Some(parent) = node.parent() else { return vec![node] };
    let path = match parent.kind() {
        "path_segment" | "type_segment" => parent.parent(),
        "member_expr" | "applied_member_expr" if field_of(node, "property").is_some() => Some(parent),
        _ => None,
    };
    let Some(mut parts) = path.and_then(dotted_names) else { return vec![node] };
    let Some(index) = parts.iter().position(|part| *part == node) else { return vec![node] };
    parts.truncate(index + 1);
    parts
}

fn has_operator(node: Node, operator: &str) -> bool {
    node.kind() == "binary_expr" && node.children(&mut node.walk()).any(|child| child.kind() == operator)
}

fn shorthand_field(node: Node) -> Option<Node> {
    node.parent().filter(|field| {
        field.kind() == "field_initializer"
            && field.child_by_field_name("name") == Some(node)
            && field.child_by_field_name("value").is_none()
    })
}

/// Limit rename to a shorthand field directly in a let pattern. Alternate
/// patterns can share bindings across branches and need their own edit plan.
fn shorthand_destructuring_binding(binding: Node, owner: Node) -> bool {
    owner.kind() == "let_statement"
        && shorthand_field(binding).and_then(|field| field.parent()).is_some_and(|pattern| {
            pattern.kind() == "construct_expr" && owner.child_by_field_name("pattern") == Some(pattern)
        })
}

/// The grammar uses expression nodes for patterns. Field roles distinguish constructors from bindings.
fn pattern_owner(node: Node) -> Option<Node> {
    let mut current = node;
    while let Some(parent) = current.parent() {
        let pattern = match parent.kind() {
            "let_statement" | "for_expr" | "match_arm" | "catch_arm" => parent.child_by_field_name("pattern"),
            "binary_expr" if has_operator(parent, "is") => parent.child_by_field_name("right"),
            "block" | "fn_item" => return None,
            _ => None,
        };
        if let Some(pattern) = pattern.filter(|pattern| *pattern == current) {
            let mut bindings = Vec::new();
            all_pattern_bindings(pattern, &mut bindings);
            return bindings.contains(&node).then_some(parent);
        }
        current = parent;
    }
    None
}

fn all_pattern_bindings<'a>(pattern: Node<'a>, out: &mut Vec<Node<'a>>) {
    match pattern.kind() {
        "identifier" | "raw_identifier" => out.push(pattern),
        "primary" | "path_segment" => {
            if let Some(child) = pattern.named_child(0) {
                all_pattern_bindings(child, out);
            }
        }
        "path" if pattern.named_child_count() == 1 => {
            if let Some(child) = pattern.named_child(0) {
                all_pattern_bindings(child, out);
            }
        }
        "argument" | "field_initializer" => {
            if let Some(value) = pattern.child_by_field_name("value") {
                all_pattern_bindings(value, out);
            } else if pattern.kind() == "field_initializer" {
                out.extend(pattern.child_by_field_name("name"));
            }
        }
        "tuple_expr" | "call_expr" | "construct_expr" => {
            for child in named_children(pattern) {
                if pattern.kind() == "tuple_expr" || matches!(child.kind(), "argument" | "field_initializer") {
                    all_pattern_bindings(child, out);
                }
            }
        }
        "binary_expr" if has_operator(pattern, "|") => {
            for child in named_children(pattern) {
                all_pattern_bindings(child, out);
            }
        }
        _ => {}
    }
}

fn all_is_bindings<'a>(condition: Node<'a>, out: &mut Vec<Node<'a>>) {
    if has_operator(condition, "is") {
        if let Some(pattern) = condition.child_by_field_name("right") {
            all_pattern_bindings(pattern, out);
        }
        return;
    }
    for child in named_children(condition) {
        all_is_bindings(child, out);
    }
}

fn names_in_list<'a>(list: Node<'a>, out: &mut Vec<Node<'a>>) {
    out.extend(named_children(list).into_iter().filter_map(|parameter| parameter.child_by_field_name("name")));
}

/// Local bindings visible at the cursor, with inner scopes and later declarations first.
fn visible_locals(node: Node, offset: usize) -> Vec<Node> {
    let mut out = Vec::new();
    let mut child = node;
    while let Some(scope) = child.parent() {
        match scope.kind() {
            "block" => {
                for statement in named_children(scope).into_iter().rev() {
                    if statement.kind() == "statement" && statement.end_byte() <= offset {
                        if let Some(binding) = statement.named_child(0).filter(|n| n.kind() == "let_statement") {
                            if let Some(pattern) = binding.child_by_field_name("pattern") {
                                all_pattern_bindings(pattern, &mut out);
                            }
                        }
                    } else if statement.kind() == "block_params" {
                        out.extend(statement.children_by_field_name("name", &mut statement.walk()));
                    }
                }
            }
            "fn_item" | "test_item" => {
                if let Some(parameters) = scope.child_by_field_name("parameters")
                    .or_else(|| named_children(scope).into_iter().find(|n| n.kind() == "parameters")) {
                    names_in_list(parameters, &mut out);
                }
            }
            "layer_item" => {
                for member in named_children(scope).into_iter().rev() {
                    if member.kind() == "let_member" && member.end_byte() <= offset {
                        out.extend(member.child_by_field_name("name"));
                    }
                }
            }
            "closure" => names_in_list(scope, &mut out),
            "for_expr" if field_of(child, "body").is_some() => {
                if let Some(pattern) = scope.child_by_field_name("pattern") {
                    all_pattern_bindings(pattern, &mut out);
                }
            }
            "loop_expr" if field_of(child, "body").is_some() => names_in_list(scope, &mut out),
            "match_arm" | "catch_arm" if field_of(child, "value").or(field_of(child, "guard")).is_some() => {
                if let Some(pattern) = scope.child_by_field_name("pattern") {
                    all_pattern_bindings(pattern, &mut out);
                }
            }
            "if_expr" | "while_expr" if field_of(child, "then").or(field_of(child, "body")).is_some() => {
                if let Some(condition) = scope.child_by_field_name("condition") {
                    all_is_bindings(condition, &mut out);
                }
            }
            _ => {}
        }
        child = scope;
    }
    out
}

fn find_local<'a>(document: &'a Document, node: Node<'a>, name: &str) -> Option<Node<'a>> {
    visible_locals(node, node.start_byte()).into_iter().find(|binding| {
        strip_raw(document.text_of(*binding)) == name && name != "_"
    })
}

fn binding_owner(binding: Node) -> Option<Node> {
    let owner = binding.parent()?;
    if matches!(owner.kind(), "parameter" | "closure_parameter" | "loop_state" | "block_params" | "let_member") {
        Some(owner)
    } else {
        pattern_owner(binding)
    }
}

/// The type annotation of a local binding.
fn binding_type(document: &Document, binding: Node) -> Option<String> {
    let typed = binding_owner(binding)?.child_by_field_name("type")?;
    Some(document.text_of(typed).to_string())
}

fn completion_word_start(text: &str, offset: usize) -> usize {
    text[..offset].trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_').len()
}

fn member_path(document: &Document, dot: usize) -> (usize, Vec<&str>) {
    let before = &document.text[..dot];
    let tail = before.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.').len();
    let path = before[tail..].trim_start_matches('.');
    let start = before.len() - path.len();
    (start, path.split('.').filter(|segment| !segment.is_empty()).collect())
}

fn member_binding<'a>(document: &'a Document, start: usize, first: &str) -> Option<Node<'a>> {
    let node = document.tree.root_node().descendant_for_byte_range(start, start + first.len())?;
    visible_locals(node, start).into_iter().find(|binding| strip_raw(document.text_of(*binding)) == first)
}

fn as_completion(declaration: &Declaration) -> Completion {
    Completion {
        label: declaration.name.clone(),
        kind: if declaration.kind == Kind::ImplMethod { Kind::Method } else { declaration.kind },
        detail: declaration.detail.clone(),
        documentation: None,
        origin: None,
    }
}

fn members_of_type<'a>(declarations: &'a [Declaration], ty: &str) -> Vec<&'a Declaration> {
    let Some(path) = type_path_head(ty) else { return vec![] };
    let allow_impl = !ty.contains('<') && declarations.iter().filter(|item| {
        matches!(item.kind, Kind::Struct | Kind::Enum)
            && matches_type_path(path, &item.name, item.namespace.as_deref())
    }).take(2).count() == 1;
    let candidates: Vec<_> = declarations.iter().filter(|d| {
        (matches!(d.kind, Kind::Field | Kind::Method) || allow_impl && d.kind == Kind::ImplMethod)
            && d.owner.as_deref().is_some_and(|owner| matches_type_path(path, owner, d.namespace.as_deref()))
    }).collect();
    candidates.iter().copied().filter(|member| {
        // Inherent members take precedence. Multiple impls with the same method
        // name require compiler dispatch and should not produce a guessed target.
        member.kind != Kind::ImplMethod
            || candidates.iter().filter(|other| other.name == member.name).take(2).count() == 1
    }).collect()
}

fn concrete_nominal<'a>(declarations: &HashMap<&str, Vec<&'a Declaration>>, path: &str, namespace: Option<&str>, kinds: &[Kind]) -> Option<&'a Declaration> {
    if !is_simple_type_path(path) {
        return None;
    }
    let name = strip_raw(path.rsplit('.').next()?);
    let mut candidates = declarations.get(name)?.iter().copied().filter(|declaration| {
        kinds.contains(&declaration.kind)
            && matches_type_path(path, &declaration.name, declaration.namespace.as_deref())
            && (path.contains('.') || declaration.namespace.as_deref() == namespace)
    });
    let item = candidates.next()?;
    candidates.next().is_none().then_some(item)
}

/// One line of whitespace-collapsed text.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The code a hover shows for the declaration whose name is `name`, and the node that owns any
/// doc comment.
fn describe<'a>(document: &'a Document, name: Node<'a>, declarations: &[Declaration]) -> Option<(String, Node<'a>)> {
    let item = binding_owner(name).or_else(|| name.parent())?;
    let text = |n: Node| one_line(document.text_of(n));
    let code = match item.kind() {
        "fn_item" => format!("{};", signature(document, item)),
        "struct_item" | "enum_item" | "trait_item" | "service_item" => document.text_of(item).trim().to_string(),
        "variant" => {
            let owner = item.parent()?.child_by_field_name("name")?;
            format!("enum {} {{ {} }}", one_line(document.text_of(owner)), text(item))
        }
        "parameter" | "closure_parameter" => {
            // The pass mode, `mut` or `move`, is not part of the `name: Type` form.
            let name = item.child_by_field_name("name")?;
            let ty = item.child_by_field_name("type")?;
            format!("{}: {}", document.text_of(name), one_line(document.text_of(ty)))
        }
        "layer_item" => {
            let end = item.child_by_field_name("body").or_else(|| item.child_by_field_name("value")).map_or(item.end_byte(), |b| b.start_byte());
            let header = one_line(&document.text[item.start_byte()..end]);
            header.trim_end_matches(&[' ', '='][..]).to_string()
        }
        "const_item" => {
            let full = document.text_of(item);
            if full.contains('\n') {
                let value = item.child_by_field_name("value")?;
                format!("{} = …", one_line(&document.text[item.start_byte()..value.start_byte()]).trim_end_matches(&[' ', '='][..]))
            } else {
                one_line(full).trim_end_matches(';').to_string()
            }
        }
        "field" | "loop_state" => text(item),
        "let_statement" | "let_member" => {
            let name_text = strip_raw(document.text_of(name));
            match type_of_let(document, name, declarations) {
                Some(t) => format!("let {name_text}: {t}"),
                None => format!("let {name_text}"),
            }
        }
        _ => return None,
    };
    Some((code, item))
}

/// The written or inferred type of the binding `name` in a `let`.
fn type_of_let(document: &Document, name: Node, declarations: &[Declaration]) -> Option<String> {
    binding_type(document, name).or_else(|| value_type(document, name, declarations))
}

/// The `///` lines directly above `item`, without their markers.
fn doc_comment(document: &Document, item: Node) -> String {
    let mut lines = Vec::new();
    let mut previous = item.prev_sibling();
    while let Some(node) = previous {
        if node.kind() != "doc_comment" {
            break;
        }
        let line = document.text_of(node).trim_start_matches("///");
        lines.push(line.strip_prefix(' ').unwrap_or(line).trim_end().to_string());
        previous = node.prev_sibling();
    }
    lines.reverse();
    lines.join("\n")
}

/// The type of an untyped `let` from its value: a struct literal's name, or a function's return
/// type, as in `let c = Config { … }` or `let c = load(path)`.
fn value_type(document: &Document, binding: Node, declarations: &[Declaration]) -> Option<String> {
    let statement = binding_owner(binding).filter(|p| matches!(p.kind(), "let_statement" | "let_member"))?;
    let value = unwrap_value(statement.child_by_field_name("value")?)?;
    match value.kind() {
        "construct_expr" => {
            let name = value.named_child(0)?;
            dotted_names(name)?;
            Some(document.text_of(name).to_string())
        }
        "call_expr" | "generic_call_expr" => called_function(document, value, declarations)?.value_type.clone(),
        _ => None,
    }
}

fn unwrap_value(mut value: Node<'_>) -> Option<Node<'_>> {
    while matches!(value.kind(), "question_expr" | "primary" | "try_result_expr")
        || value.kind() == "tuple_expr" && value.named_child_count() == 1
    {
        value = value.named_child(0)?;
    }
    Some(value)
}

fn called_function<'a>(document: &Document, value: Node, declarations: &'a [Declaration]) -> Option<&'a Declaration> {
    let function = value.child_by_field_name("function")?;
    let segments: Vec<_> = dotted_names(function)?.into_iter().map(|n| strip_raw(document.text_of(n))).collect();
    let (name, prefix) = segments.split_last()?;
    let owner = prefix.last().filter(|o| o.starts_with(|c: char| c.is_ascii_uppercase()));
    declarations.iter()
        .find(|d| matches!(d.kind, Kind::Function | Kind::Method) && d.name == *name && d.owner.as_deref() == owner.copied())
}

fn is_simple_type_path(text: &str) -> bool {
    text.split('.').all(|segment| {
        let mut chars = strip_raw(segment).bytes();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == b'_')
    })
}

/// The nominal head of a type, retaining the namespace in a path like `ps.RunSpec<T>`.
fn type_path_head(text: &str) -> Option<&str> {
    let text = text.trim().trim_start_matches("view ").trim();
    let head = text.split('<').next()?.trim();
    is_simple_type_path(head).then_some(head)
}

fn matches_type_path(path: &str, name: &str, namespace: Option<&str>) -> bool {
    match path.rsplit_once('.') {
        Some((prefix, last)) => strip_raw(last) == name && namespace == Some(prefix),
        None => strip_raw(path) == name,
    }
}

/// A function's header without its body: `fn ok(rc: i32) needs { Sys } fails { Problem }`.
fn signature(document: &Document, item: Node) -> String {
    let end = item.child_by_field_name("body").map_or(item.end_byte(), |b| b.start_byte());
    let header = &document.text[item.start_byte()..end];
    one_line(header).trim_end_matches([';', '=', ' ']).to_string()
}

fn document_namespace(document: &Document) -> Option<String> {
    let root = document.tree.root_node();
    named_children(root).into_iter().find(|item| item.kind() == "namespace_item")
        .map(|item| named_children(item).into_iter()
            .filter(|name| is_name(*name))
            .map(|name| strip_raw(document.text_of(name)))
            .collect::<Vec<_>>().join("."))
}

fn collect_fields(path: &Path, document: &Document, container: Node, owner: &str, namespace: &Option<String>, out: &mut Vec<Declaration>) {
    for field in named_children(container).into_iter().filter(|node| node.kind() == "field") {
        let Some(name) = field.child_by_field_name("name") else { continue };
        let field_type = field.child_by_field_name("type").map(|node| document.text_of(node).to_string());
        out.push(Declaration {
            owner: Some(owner.to_string()),
            name: strip_raw(document.text_of(name)).to_string(),
            kind: Kind::Field,
            detail: field_type.clone(),
            namespace: namespace.clone(),
            value_type: field_type,
            target: target(path, document, name),
            trait_origins: None,
            concrete_trait_operation: false,
            generic_function: false,
        });
    }
}

fn collect_declarations(path: &Path, document: &Document, items: &[Node], file_namespace: &Option<String>, out: &mut Vec<Declaration>) {
    for &item in items {
        let names = declaration_names(item);
        let Some(&last) = names.last() else { continue };
        let segments: Vec<_> = names.iter().map(|name| strip_raw(document.text_of(*name)).to_string()).collect();
        let lowercase_prefix: Vec<&String> = segments[..segments.len().saturating_sub(1)]
            .iter()
            .take_while(|s| s.starts_with(|c: char| c.is_ascii_lowercase()))
            .collect();
        let namespace = if lowercase_prefix.is_empty() {
            file_namespace.clone()
        } else {
            Some(lowercase_prefix.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("."))
        };
        let type_text = |field: &str| item.child_by_field_name(field).map(|t| document.text_of(t).to_string());
        match item.kind() {
            "fn_item" => {
                // `fn Teddy.find` is a method of Teddy; `fn regex.ucd.gc_mask` a namespaced function.
                let owner = (segments.len() > 1)
                    .then(|| segments[segments.len() - 2].clone())
                    .filter(|o| o.starts_with(|c: char| c.is_ascii_uppercase()));
                let kind = if owner.is_some() { Kind::Method } else { Kind::Function };
                out.push(Declaration {
                    owner,
                    name: segments.last().cloned().unwrap_or_default(),
                    kind,
                    detail: Some(signature(document, item)),
                    namespace: namespace.clone(),
                    value_type: type_text("return"),
                    target: target(path, document, last),
                    trait_origins: None,
                    concrete_trait_operation: false,
                    generic_function: item.named_children(&mut item.walk()).any(|child| child.kind() == "type_parameters"),
                });
            }
            "struct_item" | "const_item" | "layer_item" => {
                let kind = match item.kind() {
                    "struct_item" => Kind::Struct,
                    "const_item" => Kind::Constant,
                    _ => Kind::Layer,
                };
                let struct_name = segments.last().cloned().unwrap_or_default();
                out.push(Declaration {
                    owner: None,
                    name: struct_name.clone(),
                    kind,
                    detail: type_text("type"),
                    namespace: namespace.clone(),
                    value_type: type_text("type"),
                    target: target(path, document, last),
                    trait_origins: None,
                    concrete_trait_operation: false,
                    generic_function: false,
                });
                if kind == Kind::Struct {
                    collect_fields(path, document, item, &struct_name, &namespace, out);
                }
            }
            "enum_item" | "service_item" | "trait_item" => {
                let type_name = segments.last().cloned().unwrap_or_default();
                let (kind, member_kind) = if item.kind() == "enum_item" {
                    (Kind::Enum, Kind::EnumMember)
                } else if item.kind() == "trait_item" {
                    (Kind::Trait, Kind::Method)
                } else {
                    (Kind::Service, Kind::Method)
                };
                out.push(Declaration {
                    owner: None,
                    name: type_name.clone(),
                    kind,
                    detail: None,
                    namespace: namespace.clone(),
                    value_type: None,
                    target: target(path, document, last),
                    trait_origins: None,
                    concrete_trait_operation: false,
                    generic_function: false,
                });
                let members = named_children(item);
                let concrete_trait = kind == Kind::Trait && !members.iter().any(|child| child.kind() == "type_parameters");
                for member in members.into_iter().filter(|member| matches!(member.kind(), "variant" | "fn_item" | "const_item")) {
                    if let Some(member_name) = member.child_by_field_name("name") {
                        let kind = if member.kind() == "const_item" { Kind::Constant } else { member_kind };
                        let name = strip_raw(document.text_of(member_name));
                        out.push(Declaration {
                            owner: Some(type_name.clone()),
                            name: name.to_string(),
                            kind,
                            detail: (member.kind() == "fn_item").then(|| signature(document, member)),
                            namespace: namespace.clone(),
                            value_type: member.child_by_field_name("return").map(|t| document.text_of(t).to_string()),
                            target: target(path, document, member_name),
                            trait_origins: None,
                            generic_function: member.kind() == "fn_item"
                                && member.named_children(&mut member.walk()).any(|child| child.kind() == "type_parameters"),
                            concrete_trait_operation: concrete_trait && member.kind() == "fn_item" && name != "copy"
                                && member.child_by_field_name("parameters").and_then(|params| {
                                    named_children(params).into_iter().find(|parameter| parameter.kind() == "parameter")
                                }).and_then(|parameter| parameter.child_by_field_name("type"))
                                    .is_some_and(|ty| matches!(one_line(document.text_of(ty)).as_str(), "Self" | "view Self")),
                        });
                        if kind == Kind::EnumMember {
                            collect_fields(path, document, member, &format!("{type_name}.{name}"), &namespace, out);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn staged_documents(workspace: &Workspace, edits: &[SourceEdit]) -> Vec<(PathBuf, String)> {
        workspace.index.keys().map(|path| (path.clone(), workspace.document_with_edits(path, edits).unwrap())).collect()
    }

    /// A workspace of closed `files`, read from memory instead of the disk.
    fn workspace(files: &[(&str, &str)]) -> Workspace {
        let texts: HashMap<PathBuf, String> = files.iter().map(|(p, t)| (PathBuf::from(p), t.to_string())).collect();
        let mut w = Workspace::new();
        w.read = Box::new(move |path| texts.get(path).cloned());
        for (path, text) in files {
            w.set(PathBuf::from(path), text.to_string());
        }
        w
    }

    #[test]
    fn loading_a_directory_indexes_closed_readable_sources() {
        let root = std::env::temp_dir().join(format!("blood-index-sources-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = crate::ValidationDirectory(root.canonicalize().unwrap());
        fs::create_dir(root.0.join("nested")).unwrap();
        fs::create_dir(root.0.join(".hidden")).unwrap();
        for index in 0..8 {
            fs::write(root.0.join(format!("nested/source{index}.blood")), format!("fn source{index}() {{}}")).unwrap();
        }
        fs::write(root.0.join("root.blood"), "fn root() {}").unwrap();
        fs::write(root.0.join(".hidden/ignored.blood"), "fn ignored() {}").unwrap();
        fs::write(root.0.join("invalid.blood"), [0xff]).unwrap();

        let mut workspace = Workspace::new();
        assert!(workspace.declarations().is_empty());
        workspace.load_dir(&root.0);

        assert!(workspace.open.is_empty());
        assert_eq!(workspace.len(), 9);
        assert_eq!(workspace.declarations().len(), 9);
        assert!(workspace.declarations().iter().any(|item| item.name == "source7"));
    }

    #[test]
    fn closed_files_keep_only_their_declarations() {
        let (w, offset) = marked(&[
            ("native.blood", "fn ok(rc: i32) {}\n"),
            ("main.blood", "fn main() {\n    ok|(1)\n}\n"),
        ], "main.blood");
        assert!(w.open.is_empty());
        assert_eq!(w.len(), 2);
        let found = w.definition(Path::new("main.blood"), offset);
        assert_eq!(found.iter().map(|t| (t.path.to_str().unwrap(), t.start_position)).collect::<Vec<_>>(), [("native.blood", (0, 3))]);
        assert!(w.open.is_empty(), "a request must not keep a closed file loaded");
    }

    #[test]
    fn closing_a_file_drops_its_tree_and_unsaved_text() {
        let mut w = workspace(&[("main.blood", "fn saved() {}\n")]);
        w.set_open(PathBuf::from("main.blood"), "fn unsaved() {}\n".to_string(), 2);
        assert!(w.declarations().iter().any(|d| d.name == "unsaved"));
        w.close(PathBuf::from("main.blood"));
        assert!(w.open.is_empty());
        let names: Vec<_> = w.declarations().iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["saved"]);
    }

    #[test]
    fn reference_prefilter_keeps_raw_and_qualified_names() {
        assert!(contains_identifier("parse(source)", "parse"));
        assert!(contains_identifier("blood.parse(source)", "parse"));
        assert!(contains_identifier("blood.r#parse(source)", "parse"));
        assert!(!contains_identifier("parse_scoped(source); reparse(source); parse2(source)", "parse"));
    }

    #[test]
    fn a_closed_file_changed_on_disk_is_detected() {
        let disk = std::rc::Rc::new(std::cell::RefCell::new("fn ok() {}\n".to_string()));
        let mut w = Workspace::new();
        let reader = disk.clone();
        w.read = Box::new(move |_| Some(reader.borrow().clone()));
        w.set(PathBuf::from("main.blood"), disk.borrow().clone());
        assert!(w.unchanged_on_disk(Path::new("main.blood")));
        *disk.borrow_mut() = "fn ok() {}\nfn more() {}\n".to_string();
        assert!(!w.unchanged_on_disk(Path::new("main.blood")));
    }

    #[test]
    fn hover_does_not_use_an_indexed_offset_in_changed_closed_text() {
        let (mut workspace, offset) = marked(&[
            ("api.blood", "namespace demo\nfn first() -> u64 { 42 }\n"),
            ("main.blood", "namespace demo\nfn consumer() -> u64 { fir|st() }\n"),
        ], "main.blood");
        let main = Path::new("main.blood");
        assert!(workspace.hover(main, offset).unwrap().contains("fn first"));
        let read = std::mem::replace(&mut workspace.read, Box::new(|_| None));
        workspace.read = Box::new(move |path| {
            if path == Path::new("api.blood") {
                Some("namespace demo\nfn extra() -> u64 { 42 }\n".to_string())
            } else {
                read(path)
            }
        });
        assert!(workspace.hover(main, offset).is_none());
    }

    #[test]
    fn rename_refuses_when_a_closed_file_with_references_cannot_be_read() {
        let (mut workspace, offset) = marked(&[
            ("api.blood", "namespace demo\nfn ans|wer() -> u64 { 42 }\n"),
            ("main.blood", "namespace demo\nfn consumer() -> u64 { answer() }\n"),
        ], "api.blood");
        let api = Path::new("api.blood");
        assert_eq!(workspace.rename(api, offset, "result").unwrap().edits.len(), 2);
        let read = std::mem::replace(&mut workspace.read, Box::new(|_| None));
        workspace.read = Box::new(move |path| {
            if path == Path::new("main.blood") {
                None
            } else {
                read(path)
            }
        });
        assert!(workspace.rename(api, offset, "result").is_err());
    }

    /// A workspace of `files` with the `|` in `marked_path` removed, and the cursor offset it marked.
    fn marked(files: &[(&str, &str)], marked_path: &str) -> (Workspace, usize) {
        let mut files: Vec<(String, String)> = files.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect();
        let entry = files.iter_mut().find(|(p, _)| p == marked_path).expect("marked file");
        let offset = entry.1.find('|').expect("a | marks the cursor");
        entry.1.remove(offset);
        let refs: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
        (workspace(&refs), offset)
    }

    /// The text at each definition of the name that ends at the first `|` in `marked`.
    fn definitions(files: &[(&str, &str)], marked_path: &str) -> Vec<String> {
        let (w, offset) = marked(files, marked_path);
        w.definition(Path::new(marked_path), offset)
            .into_iter()
            .map(|t| {
                let doc = w.document(&t.path).unwrap();
                let (line, _) = doc.position(t.start);
                format!("{}:{}:{}", t.path.display(), line + 1, &doc.text[t.start..t.end])
            })
            .collect()
    }

    fn type_definitions(files: &[(&str, &str)], marked_path: &str) -> Vec<String> {
        let (w, offset) = marked(files, marked_path);
        w.type_definition(Path::new(marked_path), offset)
            .into_iter()
            .map(|t| {
                let doc = w.document(&t.path).unwrap();
                let (line, _) = doc.position(t.start);
                format!("{}:{}:{}", t.path.display(), line + 1, &doc.text[t.start..t.end])
            })
            .collect()
    }

    fn implementations(files: &[(&str, &str)], marked_path: &str) -> Vec<String> {
        let (w, offset) = marked(files, marked_path);
        let mut found: Vec<String> = w.implementations(Path::new(marked_path), offset)
            .into_iter()
            .map(|t| {
                let doc = w.document(&t.path).unwrap();
                let (line, _) = doc.position(t.start);
                format!("{}:{}:{}", t.path.display(), line + 1, &doc.text[t.start..t.end])
            })
            .collect();
        found.sort();
        found
    }

    #[test]
    fn rename_finds_cross_file_edits_and_rejects_existing_names() {
        let files = [
            ("api.blood", "namespace demo\nfn answer() -> u64 { 42 }\n"),
            ("main.blood", "namespace app\nfn f() -> u64 { demo.ans|wer() }\n"),
        ];
        let (workspace, offset) = marked(&files, "main.blood");
        let path = Path::new("main.blood");
        let rename = workspace.rename(path, offset, "result").unwrap();
        assert!(!rename.requires_compiler);
        assert_eq!(rename.edits.len(), 2);
        assert!(rename.edits.iter().any(|edit| edit.target.path == Path::new("api.blood")));
        assert!(workspace.rename(path, offset, "x").is_ok());
        assert!(workspace.rename(path, offset, "f").is_err());
        assert!(workspace.rename(path, offset, "if").is_err());
    }

    #[test]
    fn renames_a_local_bound_by_shorthand_destructuring() {
        let path = Path::new("main.blood");
        let (workspace, offset) = marked(&[("main.blood",
            "struct Record { value: u64 }\nfn read(record: Record) -> u64 {\n    let Record { value } = record\n    val|ue\n}\n")], "main.blood");
        assert!(workspace.prepare_rename(path, offset).is_some());
        let rename = workspace.rename(path, offset, "amount").unwrap();
        assert!(rename.requires_compiler);
        assert!(!rename.requires_blood_0_0_26);
        let renamed = staged_documents(&workspace, &rename.edits).pop().unwrap().1;
        assert_eq!(renamed,
            "struct Record { value: u64 }\nfn read(record: Record) -> u64 {\n    let Record { value: amount } = record\n    amount\n}\n");
    }

    #[test]
    fn renames_a_variant_shorthand_local_without_touching_the_shadowed_constant() {
        let path = Path::new("main.blood");
        let (workspace, offset) = marked(&[("main.blood",
            "const LIMIT: u64 = 42u64\nenum Wrapped { Item { LIMIT: u64 } }\nfn read(item: Wrapped) -> u64 {\n    let assert Wrapped.Item { LI|MIT } = item\n    LIMIT\n}\nfn limit() -> u64 { LIMIT }\n")], "main.blood");
        let rename = workspace.rename(path, offset, "amount").unwrap();
        assert!(rename.requires_compiler);
        assert!(rename.requires_blood_0_0_26);
        let renamed = staged_documents(&workspace, &rename.edits).pop().unwrap().1;
        assert_eq!(renamed,
            "const LIMIT: u64 = 42u64\nenum Wrapped { Item { LIMIT: u64 } }\nfn read(item: Wrapped) -> u64 {\n    let assert Wrapped.Item { LIMIT: amount } = item\n    amount\n}\nfn limit() -> u64 { LIMIT }\n");
    }

    #[test]
    fn renames_a_local_captured_by_a_shorthand_field() {
        let (workspace, offset) = marked(&[("main.blood",
            "struct Pair { value: u64 }\nfn f(val|ue: u64) -> Pair { Pair { value } }\n")], "main.blood");
        let rename = workspace.rename(Path::new("main.blood"), offset, "amount").unwrap();
        assert!(rename.requires_compiler);
        let renamed = staged_documents(&workspace, &rename.edits).pop().unwrap().1;
        assert_eq!(renamed,
            "struct Pair { value: u64 }\nfn f(amount: u64) -> Pair { Pair { value: amount } }\n");
    }

    #[test]
    fn renames_inferred_match_fields_of_only_the_typed_variant() {
        let model = Path::new("model.blood");
        let main = Path::new("main.blood");
        let source = "namespace model\nenum Reply { Ok { val|ue: u64 }, Err { value: u64 } }\n";
        let other = "namespace other\nenum Reply { Ok { value: u64 } }\n";
        let uses = "fn read(reply: model.Reply) -> u64 {\n    match reply {\n        .Ok { value } => value,\n        .Err { value: problem } => problem,\n    }\n}\nfn read_other(reply: other.Reply) -> u64 { match reply { .Ok { value } => value } }\n";
        let (workspace, offset) = marked(&[("model.blood", source), ("other.blood", other), ("main.blood", uses)], "model.blood");
        let rename = workspace.rename(model, offset, "amount").unwrap();
        assert!(rename.requires_compiler);
        let renamed: HashMap<_, _> = staged_documents(&workspace, &rename.edits).into_iter().collect();
        assert_eq!(renamed[model], "namespace model\nenum Reply { Ok { amount: u64 }, Err { value: u64 } }\n");
        assert_eq!(renamed[main], uses.replacen(".Ok { value }", ".Ok { amount: value }", 1));
        assert_eq!(renamed[Path::new("other.blood")], other);
    }

    #[test]
    fn refuses_inferred_match_field_rename_when_subject_type_is_unknown() {
        let source = "enum Reply { Ok { val|ue: u64 } }\nfn read() -> u64 {\n    let reply = make_reply()\n    match reply { .Ok { value: number } => number }\n}\n";
        let (workspace, offset) = marked(&[("main.blood", source)], "main.blood");
        assert!(matches!(
            workspace.rename(Path::new("main.blood"), offset, "amount"),
            Err("An inferred variant pattern's enum could not be resolved.")
        ));
    }

    #[test]
    fn renames_named_payload_fields_only_on_the_selected_variant() {
        let model = Path::new("model.blood");
        let main = Path::new("main.blood");
        let source = "namespace model\nenum Reply { Ok { val|ue: u64 }, Err { value: u64 } }\n";
        let uses = "fn make(value: u64) -> model.Reply { model.Reply.Ok { value } }\nfn other() -> model.Reply { model.Reply.Err { value: 1u64 } }\nfn read(reply: model.Reply) -> u64 {\n    match reply {\n        model.Reply.Ok { value } => value,\n        model.Reply.Err { value: problem } => problem,\n    }\n}\nfn explicit() -> model.Reply { model.Reply.Ok { value: 2u64 } }\n";
        let (workspace, offset) = marked(&[("model.blood", source), ("main.blood", uses)], "model.blood");
        let rename = workspace.rename(model, offset, "amount").unwrap();
        assert!(rename.requires_compiler);
        let renamed: HashMap<_, _> = staged_documents(&workspace, &rename.edits).into_iter().collect();
        assert_eq!(renamed[model], "namespace model\nenum Reply { Ok { amount: u64 }, Err { value: u64 } }\n");
        assert_eq!(renamed[main], "fn make(value: u64) -> model.Reply { model.Reply.Ok { amount: value } }\nfn other() -> model.Reply { model.Reply.Err { value: 1u64 } }\nfn read(reply: model.Reply) -> u64 {\n    match reply {\n        model.Reply.Ok { amount: value } => value,\n        model.Reply.Err { value: problem } => problem,\n    }\n}\nfn explicit() -> model.Reply { model.Reply.Ok { amount: 2u64 } }\n");
    }

    #[test]
    fn renames_struct_field_labels_in_destructuring_without_renaming_bindings() {
        let path = Path::new("main.blood");
        let (workspace, offset) = marked(&[
            ("model.blood", "namespace model\nstruct Record { val|ue: u64 }\n"),
            ("other.blood", "namespace other\nstruct Record { value: u64 }\n"),
            ("main.blood", "fn read(record: model.Record, other: other.Record) -> u64 {\n    let model.Record { value } = record\n    let model.Record { value: second } = record\n    let other.Record { value: third } = other\n    value + second + third\n}\n"),
        ], "model.blood");
        let rename = workspace.rename(Path::new("model.blood"), offset, "amount").unwrap();
        assert!(rename.requires_compiler);
        let renamed: HashMap<_, _> = staged_documents(&workspace, &rename.edits).into_iter().collect();
        assert_eq!(renamed[Path::new("model.blood")], "namespace model\nstruct Record { amount: u64 }\n");
        assert_eq!(renamed[Path::new("other.blood")], "namespace other\nstruct Record { value: u64 }\n");
        assert_eq!(renamed[path], "fn read(record: model.Record, other: other.Record) -> u64 {\n    let model.Record { amount: value } = record\n    let model.Record { amount: second } = record\n    let other.Record { value: third } = other\n    value + second + third\n}\n");
    }

    #[test]
    fn refuses_field_rename_when_uppercase_shorthand_would_stop_binding_a_local() {
        let (workspace, offset) = marked(&[("main.blood",
            "const LIMIT: u64 = 42u64\nstruct Record { LI|MIT: u64 }\nfn read(record: Record) -> u64 {\n    let Record { LIMIT } = record\n    LIMIT\n}\n")], "main.blood");
        assert!(workspace.rename(Path::new("main.blood"), offset, "amount").is_err());
    }

    #[test]
    fn renames_a_field_used_by_a_shorthand_initializer() {
        let (workspace, offset) = marked(&[("main.blood",
            "struct Pair { val|ue: u64 }\nfn f(value: u64) -> Pair {\n    let pair = Pair { value }\n    Pair { value: pair.value }\n}\n")], "main.blood");
        let rename = workspace.rename(Path::new("main.blood"), offset, "amount").unwrap();
        assert!(rename.requires_compiler);
        let renamed = staged_documents(&workspace, &rename.edits).pop().unwrap().1;
        assert_eq!(renamed,
            "struct Pair { amount: u64 }\nfn f(value: u64) -> Pair {\n    let pair = Pair { amount: value }\n    Pair { amount: pair.amount }\n}\n");
    }

    #[test]
    fn expanded_rename_covers_types_and_service_implementations() {
        let type_files = [
            ("model.blood", "trait Show {}\nstruct Con|fig {}\nimpl Show for Config {}\n"),
            ("main.blood", "fn load(value: Config) -> Config { value }\n"),
        ];
        let (workspace, offset) = marked(&type_files, "model.blood");
        let rename = workspace.rename(Path::new("model.blood"), offset, "Settings").unwrap();
        assert!(rename.requires_compiler);
        assert_eq!(rename.edits.len(), 4);
        assert!(!rename.edits.iter().any(|edit| {
            let target = &edit.target;
            workspace.document(&target.path).is_some_and(|document| &document.text[target.start..target.end] == "Show")
        }));
        assert!(workspace.rename(Path::new("model.blood"), offset, "settings").is_err());

        let service_files = [
            ("api.blood", "service Clock { fn no|w() -> u64; }\nfn read() -> u64 needs { Clock } { Clock.now() }\n"),
            ("layer.blood", "layer TestClock: Clock { fn now() -> u64 { 1u64 } }\n"),
        ];
        let (workspace, offset) = marked(&service_files, "api.blood");
        let rename = workspace.rename(Path::new("api.blood"), offset, "read_time").unwrap();
        assert!(rename.requires_compiler);
        assert_eq!(rename.edits.len(), 3);
        assert!(rename.edits.iter().any(|edit| {
            let target = &edit.target;
            workspace.document(&target.path).is_some_and(|document| &document.text[target.start..target.end] == "now")
                && target.path == Path::new("layer.blood")
        }));
    }

    #[test]
    fn a_let_binding() {
        let main = "fn f() -> u64 {\n    let width: u64 = 4\n    width| + 1\n}\n";
        assert_eq!(definitions(&[("main.blood", main)], "main.blood"), ["main.blood:2:width"]);
    }

    #[test]
    fn a_later_let_shadows_an_earlier_one() {
        let main = "fn f() {\n    let x = 1\n    let x = x + 1\n    x|\n}\n";
        assert_eq!(definitions(&[("main.blood", main)], "main.blood"), ["main.blood:3:x"]);
    }

    #[test]
    fn a_parameter() {
        let main = "fn ok(rc: i32) needs { Sys } fails { Problem } {\n    if rc| < 0 { fail problem(\"failed\") }\n}\n";
        assert_eq!(definitions(&[("main.blood", main)], "main.blood"), ["main.blood:1:rc"]);
    }

    #[test]
    fn a_function_in_another_file() {
        let native = "namespace thorn;\nfn ok(rc: i32) needs { Sys } fails { Problem } {}\n";
        let main = "namespace thorn;\nfn main() {\n    ok|(fd)?\n}\n";
        assert_eq!(
            definitions(&[("native.blood", native), ("main.blood", main)], "main.blood"),
            ["native.blood:2:ok"]
        );
    }

    #[test]
    fn a_type() {
        let model = "struct Problem { message: str }\n";
        let main = "fn ok(rc: i32) fails { Problem| } {}\n";
        assert_eq!(definitions(&[("model.blood", model), ("main.blood", main)], "main.blood"), ["model.blood:1:Problem"]);
    }

    #[test]
    fn a_method_called_on_its_type() {
        let teddy = "fn Teddy.from_strs(needles: [str]) -> Option<Teddy> {}\n";
        let main = "fn f() {\n    let t = Teddy.from_strs|(needles)\n}\n";
        assert_eq!(definitions(&[("teddy.blood", teddy), ("main.blood", main)], "main.blood"), ["teddy.blood:1:from_strs"]);
    }

    #[test]
    fn an_enum_variant() {
        let parts = "enum Part { Sym { set: u32 }, Nothing }\n";
        let main = "fn f() {\n    match p { Part.Sym| { set } => set, _ => 0 }\n}\n";
        assert_eq!(definitions(&[("parts.blood", parts), ("main.blood", main)], "main.blood"), ["parts.blood:1:Sym"]);
    }

    #[test]
    fn a_service_operation() {
        let native = "extern service Sys {\n    fn status(row: [u8]) = \"thorn_status\";\n}\n";
        let main = "fn f() needs { Sys } {\n    Sys.status|(row)\n}\n";
        assert_eq!(definitions(&[("native.blood", native), ("main.blood", main)], "main.blood"), ["native.blood:2:status"]);
    }

    #[test]
    fn a_function_through_its_namespace() {
        let api = "namespace ps;\nfn failure(kind: str, message: str) -> ps.Failure {}\n";
        let main = "fn f() {\n    let x = ps.failure|(\"NotFound\", \"missing\")\n}\n";
        assert_eq!(definitions(&[("api.blood", api), ("main.blood", main)], "main.blood"), ["api.blood:2:failure"]);
    }

    #[test]
    fn a_pattern_binding() {
        let main = "fn f() {\n    if id is .Some(v) { return .Some(str_get_utf8(vm.strs, v|)) }\n}\n";
        assert_eq!(definitions(&[("main.blood", main)], "main.blood"), ["main.blood:2:v"]);
    }

    #[test]
    fn a_member_of_a_local_value_is_not_guessed() {
        let lib = "fn len(s: str) -> u64 {}\n";
        let main = "fn f(lines: Vec<str>) -> u64 {\n    lines.len|()\n}\n";
        assert!(definitions(&[("lib.blood", lib), ("main.blood", main)], "main.blood").is_empty());
    }

    /// Each reference to the name at the `|` in `marked_path`, as `file:line:column`.
    fn references(files: &[(&str, &str)], marked_path: &str, include_declaration: bool) -> Vec<String> {
        let (w, offset) = marked(files, marked_path);
        let mut found: Vec<(String, u32, u32)> = w
            .references(Path::new(marked_path), offset, include_declaration)
            .into_iter()
            .map(|t| {
                let (line, column) = w.document(&t.path).unwrap().position(t.start);
                (t.path.display().to_string(), line + 1, column + 1)
            })
            .collect();
        found.sort();
        found.into_iter().map(|(path, line, column)| format!("{path}:{line}:{column}")).collect()
    }

    #[test]
    fn references_to_a_function_across_files() {
        let native = "fn ok(rc: i32) needs { Sys } fails { Problem } {}\n";
        let main = "fn main() {\n    ok(fd)?\n    ok|(lock)?\n}\n";
        let files = [("native.blood", native), ("main.blood", main)];
        assert_eq!(references(&files, "main.blood", true), ["main.blood:2:5", "main.blood:3:5", "native.blood:1:4"]);
        assert_eq!(references(&files, "main.blood", false), ["main.blood:2:5", "main.blood:3:5"]);
    }

    #[test]
    fn references_from_the_declaration() {
        let native = "fn ok|(rc: i32) {}\n";
        let main = "fn main() {\n    ok(fd)?\n}\n";
        let files = [("native.blood", native), ("main.blood", main)];
        assert_eq!(references(&files, "native.blood", true), ["main.blood:2:5", "native.blood:1:4"]);
    }

    #[test]
    fn references_to_a_local_stay_in_its_scope() {
        let main = "fn f() -> u64 {\n    let width| = 4\n    width + width\n}\nfn g(width: u64) -> u64 { width }\n";
        assert_eq!(references(&[("main.blood", main)], "main.blood", true), ["main.blood:2:9", "main.blood:3:5", "main.blood:3:13"]);
    }

    #[test]
    fn references_to_a_type() {
        let model = "struct Problem { message: str }\n";
        let main = "fn problem(message: str) -> Problem| { Problem { message } }\n";
        let files = [("model.blood", model), ("main.blood", main)];
        assert_eq!(references(&files, "main.blood", true), ["main.blood:1:29", "main.blood:1:39", "model.blood:1:8"]);
    }

    #[test]
    fn highlights_stay_in_the_current_file() {
        let native = "fn ok(rc: i32) {}\n";
        let main = "fn main(fd: u64) {\n    ok(fd)?\n    ok(f|d)?\n}\n";
        let mut w = workspace(&[("native.blood", native), ("main.blood", &main.replace('|', ""))]);
        let offset = main.find('|').unwrap();
        let spans: Vec<(usize, usize)> = w
            .highlights(Path::new("main.blood"), offset)
            .into_iter()
            .map(|t| { assert_eq!(t.path, Path::new("main.blood")); (t.start, t.end) })
            .collect();
        let text = w.document(Path::new("main.blood")).unwrap().text.clone();
        assert_eq!(spans.iter().map(|&(s, e)| &text[s..e]).collect::<Vec<_>>(), ["fd", "fd", "fd"]);
        w.set(PathBuf::from("other.blood"), "fn g() { ok(1) }\n".to_string());
        let ok = text.find("ok").unwrap();
        assert_eq!(w.highlights(Path::new("main.blood"), ok).len(), 2);
    }

    /// The completions at the `|` in `marked_path`, as `label:kind`, sorted.
    fn completions(files: &[(&str, &str)], marked_path: &str) -> Vec<String> {
        let (w, offset) = marked(files, marked_path);
        let mut found: Vec<String> = w
            .completions(Path::new(marked_path), offset)
            .into_iter()
            .map(|c| format!("{}:{:?}", c.label, c.kind))
            .collect();
        found.sort();
        found
    }

    #[test]
    fn completes_locals_in_scope_and_workspace_names() {
        let native = "const MAX_ROWS: u64 = 10\nfn ok(rc: i32) {}\nstruct Problem { message: str }\nfn Problem.show(p: Problem) {}\n";
        let main = "fn other(hidden: u64) {}\nfn main(path: str) {\n    let width: u64 = 4\n    let total = wi|\n    let later = 1\n}\n";
        let found = completions(&[("native.blood", native), ("main.blood", main)], "main.blood");
        assert_eq!(found, ["MAX_ROWS:Constant", "Problem:Struct", "main:Function", "ok:Function", "other:Function", "path:Variable", "width:Variable"]);
    }

    #[test]
    fn completes_pattern_bindings_inside_their_arm() {
        let main = "fn f(o: Option<u64>) -> u64 {\n    match o {\n        .Some(value) => val|\n    }\n}\n";
        let found = completions(&[("main.blood", main)], "main.blood");
        assert!(found.contains(&"value:Variable".to_string()), "{found:?}");
        assert!(found.contains(&"o:Variable".to_string()), "{found:?}");
    }

    const MODEL: &str = "struct Config { root: str, offline: bool }\nfn Config.load(path: str) -> Config {}\nstruct Vm { heap: Heap }\nstruct Heap { objs: Vec<u64> }\nenum Part { Sym { set: u32 }, Nothing }\nextern service Sys {\n    fn status(row: [u8]) = \"thorn_status\";\n}\n";

    #[test]
    fn completes_leading_dot_variants_from_the_expected_enum() {
        let model = "namespace model;\nenum Choice { First, Second { value: u64 } }\nenum Unrelated { Third }\n";
        let other = "namespace other;\nenum Choice { Fourth }\n";
        for source in [
            "fn choose() -> model.Choice { .| }",
            "fn choose() -> model.Choice { return .F| }",
            "fn choose() { let value: model.Choice = .| }",
            "fn use_choice(value: model.Choice) -> u64 { match value { .| => 0u64 } }",
        ] {
            assert_eq!(
                completions(&[("model.blood", model), ("other.blood", other), ("main.blood", source)], "main.blood"),
                ["First:EnumMember", "Second:EnumMember"], "{source}",
            );
        }
    }

    #[test]
    fn leading_dot_completion_requires_an_unambiguous_enum_context() {
        let model = "enum Choice { First, Second }\nstruct Record {}\n";
        for source in [
            "fn f() { let value = .| }",
            "fn f() -> Record { .| }",
            "fn f() -> Choice { .|; .First }",
            "fn f() -> Choice { let text = \".|Greeter\"; .First }",
            "fn f() -> Choice { run() { x => return .| }; .First }",
        ] {
            assert!(completions(&[("model.blood", model), ("main.blood", source)], "main.blood").is_empty(), "{source}");
        }
        let files = [("model.blood", model), ("other.blood", "namespace other;\nenum Choice { Third }\n"),
            ("main.blood", "fn f() -> Choice { .| }")];
        assert!(completions(&files, "main.blood").is_empty());
    }

    #[test]
    fn completes_fields_and_methods_of_a_typed_local() {
        let main = "fn f(cfg: Config) {\n    cfg.|\n}\n";
        assert_eq!(completions(&[("model.blood", MODEL), ("main.blood", main)], "main.blood"), ["load:Method", "offline:Field", "root:Field"]);
    }

    #[test]
    fn trait_completion_shows_the_call_without_the_receiver() {
        let api = "namespace model\nstruct Widget {}\ntrait Describe {\n    /// Describes the widget.\n    fn describe(value: Self, prefix: str) -> str;\n}\nimpl Describe for Widget { fn describe(value: Self, prefix: str) -> str { prefix } }\n";
        let main = "fn read(widget: model.Widget) { widget.| }\n";
        let (workspace, offset) = marked(&[("model.blood", api), ("main.blood", main)], "main.blood");
        let items = workspace.completions(Path::new("main.blood"), offset);
        let method = items.iter().find(|item| item.label == "describe").unwrap();
        assert_eq!(method.detail.as_deref(), Some("describe(prefix: str) -> str"));
        assert_eq!(method.documentation.as_deref(), Some("Describes the widget."));
        assert_eq!(method.origin.as_deref(), Some("model.Describe"));
    }

    #[test]
    fn completes_trait_methods_for_the_concrete_receiver() {
        let model = "namespace model\nstruct Widget {}\nstruct Other {}\ntrait Describe { fn describe(value: Self) -> u64; fn make(id: u64) -> Self; }\ntrait OtherOnly { fn other_only(value: Self) -> u64; }\n";
        let implementations = "namespace model\nimpl Describe for Widget { fn describe(value: Self) -> u64 { 1u64 } fn make(id: u64) -> Self { Widget {} } }\nimpl OtherOnly for Other { fn other_only(value: Self) -> u64 { 2u64 } }\n";
        let unrelated = "namespace unrelated\nstruct Widget {}\ntrait Secret { fn secret(value: Self) -> u64; }\nimpl Secret for Widget { fn secret(value: Self) -> u64 { 3u64 } }\n";
        let main = "fn read(item: model.Widget) { item.| }\n";
        assert_eq!(completions(&[("model.blood", model), ("impls.blood", implementations),
            ("unrelated.blood", unrelated), ("main.blood", main)], "main.blood"), ["describe:Method"]);
    }

    #[test]
    fn navigates_to_the_trait_method_implementation_on_a_concrete_value() {
        let model = "struct Widget {}\ntrait Describe { fn describe(value: Self) -> u64; }\n";
        let implementation = "impl Describe for Widget { fn describe(value: Self) -> u64 { 1u64 } }\n";
        let main = "fn read(item: Widget) -> u64 { item.des|cribe() }\n";
        assert_eq!(definitions(&[("model.blood", model), ("impl.blood", implementation),
            ("main.blood", main)], "main.blood"), ["impl.blood:1:describe"]);
    }

    #[test]
    fn leaves_ambiguous_trait_methods_unresolved_and_prefers_inherent_methods() {
        let model = "struct Widget {}\ntrait A { fn size(value: Self) -> u64; }\ntrait B { fn size(value: Self) -> u64; }\nimpl A for Widget { fn size(value: Self) -> u64 { 1u64 } }\nimpl B for Widget { fn size(value: Self) -> u64 { 2u64 } }\n";
        let main = "fn read(item: Widget) -> u64 { item.si|ze() }\n";
        assert!(definitions(&[("model.blood", model), ("main.blood", main)], "main.blood").is_empty());
        let companion = "fn Widget.size(value: Widget) -> u64 { 3u64 }\n";
        assert_eq!(definitions(&[("model.blood", model), ("companion.blood", companion), ("main.blood", main)],
            "main.blood"), ["companion.blood:1:size"]);
    }

    #[test]
    fn completes_fields_on_an_explicit_generic_local() {
        let model = "struct Box<T> { value: T }\nstruct Item { label: str }\n";
        let main = "fn read(box: Box<Item>) { box.| }\n";
        let (workspace, offset) = marked(&[("model.blood", model), ("main.blood", main)], "main.blood");
        assert_eq!(workspace.completions(Path::new("main.blood"), offset), [
            Completion { label: "value".into(), kind: Kind::Field, detail: Some("Item".into()),
                documentation: None, origin: None }
        ]);
        let main = "fn read(box: Box<Item>) { box.value.| }\n";
        assert_eq!(completions(&[("model.blood", model), ("main.blood", main)], "main.blood"), ["label:Field"]);
    }

    #[test]
    fn navigates_to_the_substituted_type_of_a_generic_field() {
        let model = "namespace model\nstruct Box<L, R> { left: L, right: R }\nstruct Item { label: str }\n";
        let other = "namespace other\nstruct Item { other_label: str }\n";
        let main = "fn read(box: model.Box<u64, model.Item>) { box.ri|ght }\n";
        let files = [("model.blood", model), ("other.blood", other), ("main.blood", main)];
        assert_eq!(definitions(&files, "main.blood"), ["model.blood:2:right"]);
        assert_eq!(type_definitions(&files, "main.blood"), ["model.blood:3:Item"]);
    }

    #[test]
    fn follows_field_types_through_a_chain() {
        let main = "fn f(mut vm: Vm) {\n    vm.heap.o|\n}\n";
        assert_eq!(completions(&[("model.blood", MODEL), ("main.blood", main)], "main.blood"), ["objs:Field"]);
    }

    #[test]
    fn takes_an_untyped_let_type_from_its_value() {
        let main = "fn f() {\n    let c = Config { root: \"\", offline: false }\n    c.|\n}\n";
        assert_eq!(completions(&[("model.blood", MODEL), ("main.blood", main)], "main.blood"), ["load:Method", "offline:Field", "root:Field"]);
    }

    #[test]
    fn suggests_inlay_types_only_for_inferred_simple_bindings() {
        let main = "fn f() {\n    let made = Config { root: \"\", offline: false }\n    let loaded = Config.load(\"x\")\n    let written: Config = made\n    let (left, right) = pair\n}\n";
        let w = workspace(&[("model.blood", MODEL), ("main.blood", main)]);
        let path = Path::new("main.blood");
        let document = w.document(path).unwrap();
        let inferred = HashMap::new();
        let hints = w.type_hints(path, &document, 0, main.len(), &inferred);
        assert_eq!(
            hints,
            [
                TypeHint { offset: main.find("made").unwrap() + "made".len(), label: ": Config".to_string() },
                TypeHint { offset: main.find("loaded").unwrap() + "loaded".len(), label: ": Config".to_string() },
            ]
        );
        let loaded = main.find("loaded").unwrap();
        assert_eq!(w.type_hints(path, &document, loaded, loaded + 6, &inferred), [hints[1].clone()]);
    }

    #[test]
    fn navigates_to_written_and_inferred_type_definitions() {
        let parameter = "fn use_config(config: Config) { config|.root }\n";
        assert_eq!(
            type_definitions(&[("model.blood", MODEL), ("main.blood", parameter)], "main.blood"),
            ["model.blood:1:Config"]
        );

        let inferred = "fn f() {\n    let config = Config.load(\"x\")\n    config|.root\n}\n";
        assert_eq!(
            type_definitions(&[("model.blood", MODEL), ("main.blood", inferred)], "main.blood"),
            ["model.blood:1:Config"]
        );

        let returned = "fn f() { Config.lo|ad(\"x\") }\n";
        assert_eq!(
            type_definitions(&[("model.blood", MODEL), ("main.blood", returned)], "main.blood"),
            ["model.blood:1:Config"]
        );
    }

    #[test]
    fn type_definition_ignores_primitives_and_unknown_types() {
        let main = "fn f(count: u64, missing: Missing) { count| }\n";
        assert!(type_definitions(&[("main.blood", main)], "main.blood").is_empty());
    }

    #[test]
    fn navigates_from_traits_to_impl_types_and_members() {
        let api = "trait Sho|w { fn show(value: Self) -> str; }\nstruct User {}\nstruct Group {}\n";
        let implementations_file = "impl Show for User { fn show(value: User) -> str { \"user\" } }\nimpl Show for Group { fn show(value: Group) -> str { \"group\" } }\n";
        assert_eq!(
            implementations(&[("api.blood", api), ("impls.blood", implementations_file)], "api.blood"),
            ["impls.blood:1:User", "impls.blood:2:Group"]
        );

        let api = "trait Show { fn sh|ow(value: Self) -> str; }\nstruct User {}\nstruct Group {}\n";
        assert_eq!(
            implementations(&[("api.blood", api), ("impls.blood", implementations_file)], "api.blood"),
            ["impls.blood:1:show", "impls.blood:2:show"]
        );
    }

    #[test]
    fn navigates_from_services_to_layers_and_operations() {
        let api = "service Clo|ck { fn now() -> u64; }\n";
        let layers = "layer SystemClock: Clock { fn now() -> u64 { 1u64 } }\nlayer TestClock: Clock { fn now() -> u64 { 2u64 } }\n";
        assert_eq!(
            implementations(&[("api.blood", api), ("layers.blood", layers)], "api.blood"),
            ["layers.blood:1:SystemClock", "layers.blood:2:TestClock"]
        );

        let operation = "service Clock { fn no|w() -> u64; }\n";
        assert_eq!(
            implementations(&[("api.blood", operation), ("layers.blood", layers)], "api.blood"),
            ["layers.blood:1:now", "layers.blood:2:now"]
        );
    }

    #[test]
    fn shows_a_call_signature_and_tracks_the_active_parameter() {
        let api = "/// Renders a value.\nfn render(path: str, count: u64) -> str {}\n";
        let main = "fn f() {\n    render(\"x\", count: 2)\n}\n";
        let w = workspace(&[("api.blood", api), ("main.blood", main)]);
        let second = main.find("count: 2").unwrap() + 2;
        assert_eq!(w.signature_help(Path::new("main.blood"), second), Some(CallSignature {
            label: "fn render(path: str, count: u64) -> str".to_string(),
            parameters: vec!["path: str".to_string(), "count: u64".to_string()],
            documentation: Some("Renders a value.".to_string()),
            active_parameter: 1,
        }));
        assert_eq!(w.signature_help(Path::new("main.blood"), main.find("\"x\"").unwrap()), Some(CallSignature {
            active_parameter: 0,
            ..w.signature_help(Path::new("main.blood"), second).unwrap()
        }));
        assert!(w.signature_help(Path::new("main.blood"), main.find("fn f").unwrap()).is_none());
    }

    #[test]
    fn references_follow_the_base_of_a_labeled_update_call() {
        let main = "fn f(base: Config) {\n    Config.make(root: \"\", ..base|)\n}\n";
        assert_eq!(
            definitions(&[("main.blood", main)], "main.blood"),
            ["main.blood:1:base"]
        );
        let document = Document::parse(main.replace('|', ""));
        assert!(!document.tree.root_node().has_error());
    }

    #[test]
    fn completes_enum_variants_and_service_operations() {
        let variants = "fn f() {\n    let p = Part.|\n}\n";
        assert_eq!(completions(&[("model.blood", MODEL), ("main.blood", variants)], "main.blood"), ["Nothing:EnumMember", "Sym:EnumMember"]);
        let operations = "fn f() needs { Sys } {\n    Sys.|\n}\n";
        assert_eq!(completions(&[("model.blood", MODEL), ("main.blood", operations)], "main.blood"), ["status:Method"]);
    }

    #[test]
    fn completes_a_namespace() {
        let api = "namespace ps;\nfn failure(kind: str) -> str {}\nconst KIND_ORDINARY: u8 = 0u8\n";
        let main = "namespace thorn;\nfn f() {\n    ps.|\n}\n";
        assert_eq!(completions(&[("api.blood", api), ("main.blood", main)], "main.blood"), ["KIND_ORDINARY:Constant", "failure:Function"]);
    }

    #[test]
    fn suggests_nothing_for_a_type_outside_the_workspace() {
        let main = "fn f(lines: Vec<str>) {\n    lines.|\n}\n";
        assert!(completions(&[("model.blood", MODEL), ("main.blood", main)], "main.blood").is_empty());
    }

    /// The hover text for the name at the `|` in `marked_path`.
    fn hover(files: &[(&str, &str)], marked_path: &str) -> Option<String> {
        let (w, offset) = marked(files, marked_path);
        w.hover(Path::new(marked_path), offset)
    }

    #[test]
    fn hover_shows_a_function_signature_and_its_doc_comment() {
        let native = "/// Fails when a native call returns a negative code.\nfn ok(rc: i32) needs { Sys } fails { Problem } {\n    if rc < 0 { fail problem(\"failed\") }\n}\n";
        let main = "fn main() {\n    ok|(fd)?\n}\n";
        assert_eq!(
            hover(&[("native.blood", native), ("main.blood", main)], "main.blood").as_deref(),
            Some("```blood\nfn ok(rc: i32) needs { Sys } fails { Problem };\n```\n\nFails when a native call returns a negative code.")
        );
    }

    #[test]
    fn hover_shows_a_local_or_parameter_type() {
        let main = "fn f(rc: i32) -> u64 {\n    let width: u64 = 4\n    width| + rc\n}\n";
        assert_eq!(hover(&[("main.blood", main)], "main.blood").as_deref(), Some("```blood\nlet width: u64\n```"));
        let main = "fn f(rc: i32) -> u64 {\n    let width: u64 = 4\n    width + rc|\n}\n";
        assert_eq!(hover(&[("main.blood", main)], "main.blood").as_deref(), Some("```blood\nrc: i32\n```"));
    }

    /// Hover fragments must be valid in their surrounding declaration or binding context.
    #[test]
    fn every_hover_snippet_parses() {
        let model = format!("{MODEL}/// A failure.\nstruct Problem {{ message: str }}\nconst MAX_ROWS: u64 = 10\nfn ok(rc: i32) needs {{ Sys }} fails {{ Problem }} {{}}\n");
        let main = "fn f(mut vm: Vm, cfg: Config, p: Problem) -> u64 {\n    let width: u64 = 4\n    let c = Config { root: \"\", offline: false }\n    ok(1)?\n    Sys.status(row)\n    let q = Part.Sym { set: 1 }\n    cfg.root\n    vm.heap.objs\n    width + MAX_ROWS\n    c\n}\n";
        let w = workspace(&[("model.blood", &model), ("main.blood", main)]);
        let names = ["vm", "cfg", "Problem", "width", "c", "ok", "status", "Sym", "root", "objs", "MAX_ROWS"];
        for name in names {
            let offset = main.rfind(name).unwrap();
            let text = w.hover(Path::new("main.blood"), offset).unwrap_or_else(|| panic!("no hover for {name}"));
            let code = text.trim_start_matches("```blood\n").split("\n```").next().unwrap();
            let source = if matches!(name, "vm" | "cfg" | "root" | "objs") {
                format!("struct Hover {{ {code} }}")
            } else if code.starts_with("let ") {
                format!("fn hover() {{ {code} = 0 }}")
            } else {
                code.to_string()
            };
            let tree = Document::parse(source);
            assert!(!tree.tree.root_node().has_error(), "hover for {name} does not parse: {code}");
        }
    }

    #[test]
    fn hover_shows_a_field_of_a_typed_local() {
        let main = "fn f(cfg: Config) -> str {\n    cfg.root|\n}\n";
        assert_eq!(hover(&[("model.blood", MODEL), ("main.blood", main)], "main.blood").as_deref(), Some("```blood\nroot: str\n```"));
    }

    #[test]
    fn definition_follows_a_field_of_a_typed_local() {
        let main = "fn f(mut vm: Vm) {\n    vm.heap.objs|\n}\n";
        assert_eq!(definitions(&[("model.blood", MODEL), ("main.blood", main)], "main.blood"), ["model.blood:4:objs"]);
    }

    #[test]
    fn hover_shows_a_type_and_a_constant() {
        let model = "/// A failure shown to the user.\nstruct Problem { message: str }\nconst MAX_ROWS: u64 = 10\n";
        let main = "fn f(p: Problem|) -> u64 { MAX_ROWS }\n";
        assert_eq!(
            hover(&[("model.blood", model), ("main.blood", main)], "main.blood").as_deref(),
            Some("```blood\nstruct Problem { message: str }\n```\n\nA failure shown to the user.")
        );
        let main = "fn f(p: Problem) -> u64 { MAX_ROWS| }\n";
        assert_eq!(hover(&[("model.blood", model), ("main.blood", main)], "main.blood").as_deref(), Some("```blood\nconst MAX_ROWS: u64 = 10\n```"));
    }

    #[test]
    fn positions_count_utf16_units() {
        let document = Document::parse("let s = \"café 🚀\"\nx\n".to_string());
        let rocket = document.text.find('🚀').unwrap();
        assert_eq!(document.position(rocket), (0, 14));
        assert_eq!(document.offset(0, 14), rocket);
        assert_eq!(document.offset(1, 0), document.text.find('x').unwrap());
    }
}

/// Reports how many plain calls resolve in the historical Thorn and Psychoscript corpus.
#[cfg(test)]
mod real_sources {
    use super::*;

    #[test]
    #[ignore]
    fn plain_calls_resolve() {
        let sources = crate::grammar::legacy_test_sources();
        for project in ["thorn", "psychoscript/blood"] {
            let mut workspace = Workspace::new();
            workspace.load_dir_including_hidden(&sources.join(project));
            let (mut calls, mut resolved) = (0, 0);
            let mut unresolved: HashMap<String, usize> = HashMap::new();
            for path in workspace.index.keys() {
                let Some(document) = workspace.document(path) else { continue };
                let mut stack = vec![document.tree.root_node()];
                while let Some(node) = stack.pop() {
                    let mut cursor = node.walk();
                    stack.extend(node.named_children(&mut cursor));
                    if node.kind() != "call_expr" {
                        continue;
                    }
                    let Some(function) = node.child_by_field_name("function") else { continue };
                    let Some(names) = dotted_names(function) else { continue };
                    let [function] = names.as_slice() else { continue };
                    calls += 1;
                    if workspace.definition(path, function.start_byte()).is_empty() {
                        *unresolved.entry(document.text_of(*function).to_string()).or_default() += 1;
                    } else {
                        resolved += 1;
                    }
                }
            }
            let mut top: Vec<_> = unresolved.into_iter().collect();
            top.sort_by(|a, b| b.1.cmp(&a.1));
            println!("{project}: {resolved}/{calls} plain calls resolve; most common misses: {:?}", &top[..top.len().min(8)]);
        }
    }
}

#[cfg(test)]
mod real_sources_timing {
    use super::*;

    /// Times a references search for a widely used function. Run with
    /// `cargo test --release -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn references_are_fast_enough() {
        let root = crate::grammar::legacy_test_sources().join("psychoscript/blood");
        let mut workspace = Workspace::new();
        workspace.load_dir_including_hidden(&root);
        let path = workspace.index.keys().find(|p| p.ends_with("psychoscript/src/vm.blood"))
            .expect("vm.blood");
        let document = workspace.document(path).unwrap();
        let offset = document.text.find("vm_throw_type(").expect("a call");
        let started = std::time::Instant::now();
        let found = workspace.references(path, offset, true);
        println!("{} references in {:?}", found.len(), started.elapsed());
    }
}
