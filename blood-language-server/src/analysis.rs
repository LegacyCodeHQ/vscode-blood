//! Parses Blood files and resolves names to their declarations.
//!
//! Blood has no imports: every top-level declaration in a namespace is visible to every file in
//! the package, so a workspace-wide index of declarations answers most lookups. Local names
//! (parameters, `let` bindings, loop and pattern bindings) are resolved by walking up the tree.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use tree_sitter::{Node, Parser, Tree};

/// A parsed file.
pub struct Document {
    pub text: String,
    pub tree: Tree,
    line_starts: Vec<usize>,
}

impl Document {
    pub fn parse(text: String) -> Document {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_blood::LANGUAGE.into())
            .expect("the Blood grammar loads");
        let tree = parser.parse(&text, None).expect("parsing returns a tree");
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        Document { text, tree, line_starts }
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    pub start: usize,
    pub end: usize,
}

/// What a completion or declaration names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Variable,
    Function,
    Method,
    Struct,
    Enum,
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
}

/// A top-level declaration. `owner` is set for members: a method's type in `fn Teddy.find`, an
/// enum for its variants, a service for its operations.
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
}

#[derive(Default)]
pub struct Workspace {
    documents: HashMap<PathBuf, Document>,
}

impl Workspace {
    pub fn new() -> Workspace {
        Workspace::default()
    }

    pub fn set(&mut self, path: PathBuf, text: String) {
        self.documents.insert(path, Document::parse(text));
    }

    pub fn close(&mut self, path: PathBuf) {
        match fs::read_to_string(&path) {
            Ok(text) => self.set(path, text),
            Err(_) => { self.documents.remove(&path); }
        }
    }

    pub fn len(&self) -> usize {
        self.documents.len()
    }

    pub fn document(&self, path: &Path) -> Option<&Document> {
        self.documents.get(path)
    }

    /// Loads every `.blood` file under `root`, skipping hidden folders and build output.
    pub fn load_dir(&mut self, root: &Path) {
        self.load(root, false);
    }

    #[cfg(test)]
    fn load_dir_including_hidden(&mut self, root: &Path) {
        self.load(root, true);
    }

    fn load(&mut self, root: &Path, hidden: bool) {
        let Ok(entries) = fs::read_dir(root) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if (name.starts_with('.') && !hidden) || name == ".git" || name == "node_modules" || name == "target" {
                continue;
            }
            if path.is_dir() {
                self.load(&path, hidden);
            } else if name.ends_with(".blood") {
                if let Ok(text) = fs::read_to_string(&path) {
                    self.set(path, text);
                }
            }
        }
    }

    /// Where the name at `offset` in `path` is declared.
    pub fn definition(&self, path: &Path, offset: usize) -> Vec<Target> {
        let Some(document) = self.documents.get(path) else { return vec![] };
        let Some(node) = name_at(document, offset) else { return vec![] };
        self.resolve(&self.declarations(), path, document, node)
    }

    /// Every use of the name at `offset` in `path`: each name in the workspace that resolves to
    /// the same declaration, and the declaration itself when `include_declaration` is set.
    pub fn references(&self, path: &Path, offset: usize, include_declaration: bool) -> Vec<Target> {
        self.find_uses(path, offset, include_declaration, false)
    }

    /// The uses of the name at `offset` within `path` itself, its declaration included, for an
    /// editor to highlight as the cursor moves.
    pub fn highlights(&self, path: &Path, offset: usize) -> Vec<Target> {
        self.find_uses(path, offset, true, true)
    }

    fn find_uses(&self, path: &Path, offset: usize, include_declaration: bool, this_file_only: bool) -> Vec<Target> {
        let Some(document) = self.documents.get(path) else { return vec![] };
        let Some(node) = name_at(document, offset) else { return vec![] };
        let declarations = self.declarations();
        let targets = self.resolve(&declarations, path, document, node);
        if targets.is_empty() {
            return vec![];
        }
        let name = strip_raw(document.text_of(node));
        let mut found = Vec::new();
        for (other_path, other) in &self.documents {
            if this_file_only && other_path != path {
                continue;
            }
            let mut stack = vec![other.tree.root_node()];
            while let Some(candidate) = stack.pop() {
                let mut cursor = candidate.walk();
                stack.extend(candidate.named_children(&mut cursor));
                if !matches!(candidate.kind(), "identifier" | "type_identifier") || strip_raw(other.text_of(candidate)) != name {
                    continue;
                }
                let here = target(other_path, candidate);
                let is_declaration = targets.contains(&here);
                if is_declaration && !include_declaration {
                    continue;
                }
                if is_declaration || self.resolve(&declarations, other_path, other, candidate).iter().any(|t| targets.contains(t)) {
                    found.push(here);
                }
            }
        }
        found
    }

    /// Names to suggest at `offset`: the locals in scope there, then every top-level declaration
    /// in the workspace. After a `.` it suggests nothing yet.
    pub fn completions(&self, path: &Path, offset: usize) -> Vec<Completion> {
        let Some(document) = self.documents.get(path) else { return vec![] };
        let text = &document.text;
        let start = text[..offset].trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_').len();
        if text[..start].ends_with('.') {
            return self.member_completions(document, start - 1);
        }
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let root = document.tree.root_node();
        // The word being typed, or the smallest node around the cursor when nothing is typed yet.
        if let Some(node) = root.descendant_for_byte_range(start, offset) {
            for binding in visible_locals(document, node, start) {
                let label = strip_raw(document.text_of(binding)).to_string();
                if seen.insert(label.clone()) {
                    out.push(Completion { label, kind: Kind::Variable, detail: binding_type(document, binding) });
                }
            }
        }
        for declaration in self.declarations() {
            if declaration.owner.is_none() && seen.insert(declaration.name.clone()) {
                out.push(Completion { label: declaration.name, kind: declaration.kind, detail: declaration.detail });
            }
        }
        out
    }

    /// Suggestions after the `.` at `dot`, from what the path before it names: a local's type, a
    /// type's members, or a namespace's declarations.
    fn member_completions(&self, document: &Document, dot: usize) -> Vec<Completion> {
        let before = &document.text[..dot];
        let path_start = before
            .trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.')
            .len();
        let path = before[path_start..].trim_start_matches('.');
        let segments: Vec<&str> = path.split('.').filter(|s| !s.is_empty()).collect();
        let Some((first, rest)) = segments.split_first() else { return vec![] };
        let declarations = self.declarations();
        let as_completion = |d: &Declaration| Completion { label: d.name.clone(), kind: d.kind, detail: d.detail.clone() };

        let root = document.tree.root_node();
        let first_start = path_start + (before[path_start..].len() - path.len());
        let local = root
            .descendant_for_byte_range(first_start, first_start + first.len())
            .and_then(|node| {
                visible_locals(document, node, first_start)
                    .into_iter()
                    .find(|b| strip_raw(document.text_of(*b)) == *first)
            });

        if let Some(binding) = local {
            // A value: follow its declared type through each field in the chain.
            let Some(mut type_name) = type_of_binding(document, binding, &declarations) else {
                return vec![];
            };
            for field in rest {
                match field_type(&declarations, &type_name, field) {
                    Some(t) => type_name = t,
                    None => return vec![],
                }
            }
            return declarations
                .iter()
                .filter(|d| d.owner.as_deref() == Some(type_name.as_str()) && matches!(d.kind, Kind::Field | Kind::Method))
                .map(as_completion)
                .collect();
        }

        let last = segments.last().expect("a path has a segment");
        if last.starts_with(|c: char| c.is_ascii_uppercase()) {
            // A type, enum or service: its methods, variants or operations.
            return declarations
                .iter()
                .filter(|d| d.owner.as_deref() == Some(*last) && d.kind != Kind::Field)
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

    /// What the name at `offset` is, as Markdown: its signature or type in a Blood code block,
    /// followed by the doc comment above its declaration.
    pub fn hover(&self, path: &Path, offset: usize) -> Option<String> {
        let document = self.documents.get(path)?;
        let node = name_at(document, offset)?;
        let declarations = self.declarations();
        let target = self.resolve(&declarations, path, document, node).into_iter().next()?;
        let home = self.documents.get(&target.path)?;
        let name = home.tree.root_node().named_descendant_for_byte_range(target.start, target.end)?;
        let (code, item) = describe(home, name, &declarations)?;
        let docs = doc_comment(home, item);
        let mut text = format!("```blood\n{code}\n```");
        if !docs.is_empty() {
            text.push_str("\n\n");
            text.push_str(&docs);
        }
        Some(text)
    }

    fn resolve(&self, declarations: &[Declaration], path: &Path, document: &Document, node: Node) -> Vec<Target> {
        let name = strip_raw(document.text_of(node));

        if is_declaration_name(node) {
            return vec![target(path, node)];
        }
        if is_value_name(node) {
            if let Some(local) = find_local(document, node, name) {
                return vec![target(path, local)];
            }
        }

        let segments = qualified_name(document, node);
        // A member of a local value, such as `vm.heap.objs`, is found through the value's type.
        if segments.len() > 1 {
            if let Some(root) = local_root(document, node) {
                let binding = find_local(document, root, strip_raw(document.text_of(root)));
                let Some(mut type_name) = binding.and_then(|b| type_of_binding(document, b, declarations)) else {
                    return vec![];
                };
                let (last, middle) = segments[1..].split_last().expect("a member has a name");
                for field in middle {
                    match field_type(declarations, &type_name, field) {
                        Some(next) => type_name = next,
                        None => return vec![],
                    }
                }
                return declarations
                    .iter()
                    .filter(|d| d.owner.as_deref() == Some(type_name.as_str()) && &d.name == last && matches!(d.kind, Kind::Field | Kind::Method))
                    .map(|d| d.target.clone())
                    .collect();
            }
        }
        let (last, prefix) = segments.split_last().expect("a name has a segment");
        let owner = prefix.last();
        let members: Vec<Target> = match owner {
            Some(owner) => declarations
                .iter()
                .filter(|d| d.owner.as_deref() == Some(owner.as_str()) && &d.name == last)
                .map(|d| d.target.clone())
                .collect(),
            None => vec![],
        };
        if !members.is_empty() {
            return members;
        }
        // A plain name, or one reached through a namespace such as `ps.failure`.
        if owner.is_none_or(|o| o.starts_with(|c: char| c.is_ascii_lowercase())) {
            return declarations
                .iter()
                .filter(|d| d.owner.is_none() && &d.name == last)
                .map(|d| d.target.clone())
                .collect();
        }
        vec![]
    }

    pub(crate) fn document_declarations(&self, path: &Path) -> Vec<Declaration> {
        let mut out = Vec::new();
        if let Some(document) = self.document(path) {
            collect_declarations(path, document, &mut out);
        }
        out
    }

    pub(crate) fn declarations(&self) -> Vec<Declaration> {
        let mut out = Vec::new();
        for (path, document) in &self.documents {
            collect_declarations(path, document, &mut out);
        }
        out
    }
}

fn target(path: &Path, node: Node) -> Target {
    Target { path: path.to_path_buf(), start: node.start_byte(), end: node.end_byte() }
}

fn strip_raw(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// The identifier or type identifier at `offset`, also when the cursor sits just after it.
fn name_at(document: &Document, offset: usize) -> Option<Node<'_>> {
    let root = document.tree.root_node();
    for at in [offset, offset.saturating_sub(1)] {
        if let Some(node) = root.named_descendant_for_byte_range(at, at) {
            if matches!(node.kind(), "identifier" | "type_identifier") {
                return Some(node);
            }
        }
    }
    None
}

fn field_of<'a>(node: Node<'a>, field: &str) -> Option<Node<'a>> {
    node.parent().and_then(|p| p.child_by_field_name(field)).filter(|n| *n == node)
}

/// The last segment of a declaration's name, which may be dotted: `fn Teddy.find`, `struct ps.Labels`.
fn last_segment(name: Node) -> Node {
    match name.kind() {
        "scoped_identifier" | "scoped_type_identifier" => name.child_by_field_name("name").unwrap_or(name),
        _ => name,
    }
}

const DECLARATIONS: &[&str] = &[
    "function_declaration",
    "function_signature",
    "struct_declaration",
    "enum_declaration",
    "enum_variant",
    "const_declaration",
    "service_declaration",
    "layer_declaration",
    "field_declaration",
];

/// Whether `node` is the name a declaration, parameter or binding introduces.
fn is_declaration_name(node: Node) -> bool {
    let mut name = node;
    // Climb out of a dotted declaration name such as `regex.ucd.Fold`.
    while let Some(parent) = name.parent() {
        if matches!(parent.kind(), "scoped_identifier" | "scoped_type_identifier") && field_of(name, "name").is_some() {
            name = parent;
        } else {
            break;
        }
    }
    let Some(parent) = name.parent() else { return false };
    let declared = parent.child_by_field_name("name") == Some(name)
        && (DECLARATIONS.contains(&parent.kind()) || matches!(parent.kind(), "parameter" | "loop_binding"));
    declared || is_binding(node)
}

/// Whether `node` is a name used as a value, which may be a local.
fn is_value_name(node: Node) -> bool {
    if node.kind() != "identifier" {
        return false;
    }
    let Some(parent) = node.parent() else { return false };
    match parent.kind() {
        "member_expression" => field_of(node, "value").is_some(),
        "scoped_identifier" | "scoped_type_identifier" | "attribute" => false,
        "field_initializer" => field_of(node, "value").is_some() || parent.child_by_field_name("value").is_none(),
        "named_argument" | "field_declaration" => false,
        _ => true,
    }
}

/// The dotted name `node` ends, such as `["regex", "ucd", "gc_mask"]` for the callee of
/// `regex.ucd.gc_mask(x)`.
fn qualified_name(document: &Document, node: Node) -> Vec<String> {
    let name = strip_raw(document.text_of(node)).to_string();
    let scope = node.parent().and_then(|parent| match parent.kind() {
        "member_expression" if field_of(node, "member").is_some() => parent.child_by_field_name("value"),
        "scoped_identifier" | "scoped_type_identifier" if field_of(node, "name").is_some() => {
            parent.child_by_field_name("scope")
        }
        _ => None,
    });
    let mut segments = Vec::new();
    match scope {
        Some(scope) if dotted_segments(document, scope, &mut segments) => {}
        _ => segments.clear(),
    }
    segments.push(name);
    segments
}

/// Appends the names in a dotted path such as `a.b.c`; false if it holds anything else, like a call.
fn dotted_segments(document: &Document, node: Node, out: &mut Vec<String>) -> bool {
    match node.kind() {
        "identifier" | "type_identifier" => {
            out.push(strip_raw(document.text_of(node)).to_string());
            true
        }
        "member_expression" | "scoped_identifier" | "scoped_type_identifier" => {
            let (left, right) = match node.kind() {
                "member_expression" => ("value", "member"),
                _ => ("scope", "name"),
            };
            match (node.child_by_field_name(left), node.child_by_field_name(right)) {
                (Some(l), Some(r)) => dotted_segments(document, l, out) && dotted_segments(document, r, out),
                _ => false,
            }
        }
        _ => false,
    }
}

/// The local value at the root of a member chain ending at `node`, such as `vm` in `vm.heap.objs`.
fn local_root<'a>(document: &'a Document, node: Node<'a>) -> Option<Node<'a>> {
    let mut current = node;
    while let Some(parent) = current.parent() {
        if parent.kind() == "member_expression" && field_of(current, "member").is_some() {
            current = parent.child_by_field_name("value")?;
            while current.kind() == "member_expression" {
                current = current.child_by_field_name("value")?;
            }
            if current.kind() != "identifier" {
                return None;
            }
            let name = strip_raw(document.text_of(current));
            return find_local(document, current, name).map(|_| current);
        }
        break;
    }
    None
}

/// The binding of a local `name` visible at `node`: a `let`, a parameter, or a loop or pattern
/// binding. The nearest one wins, so a later `let` shadows an earlier one.
fn find_local<'a>(document: &'a Document, node: Node<'a>, name: &str) -> Option<Node<'a>> {
    let mut child = node;
    while let Some(scope) = child.parent() {
        let found = match scope.kind() {
            "block" | "layer_body" => {
                let mut cursor = scope.walk();
                let statements: Vec<Node> = scope.named_children(&mut cursor).collect();
                statements
                    .iter()
                    .filter(|s| s.kind() == "let_declaration" && s.end_byte() <= child.start_byte())
                    .filter_map(|s| s.child_by_field_name("pattern"))
                    .filter_map(|p| pattern_binding(document, p, name))
                    .last()
            }
            "function_declaration" | "test_declaration" => scope
                .child_by_field_name("parameters")
                .and_then(|p| parameter_named(document, p, name)),
            "closure_expression" => scope
                .child_by_field_name("parameters")
                .and_then(|p| parameter_named(document, p, name)),
            "for_expression" if field_of(child, "body").is_some() => scope
                .child_by_field_name("pattern")
                .and_then(|p| pattern_binding(document, p, name)),
            "loop_expression" if field_of(child, "body").is_some() => scope
                .child_by_field_name("bindings")
                .and_then(|b| parameter_named(document, b, name)),
            "match_arm" if field_of(child, "value").is_some() => scope
                .child_by_field_name("pattern")
                .and_then(|p| pattern_binding(document, p, name)),
            "if_expression" | "while_expression" if field_of(child, "consequence").or(field_of(child, "body")).is_some() => {
                scope.child_by_field_name("condition").and_then(|c| is_binding_in(document, c, name))
            }
            "catch_clause" => None,
            _ => None,
        };
        if found.is_some() {
            return found;
        }
        child = scope;
    }
    None
}

/// A parameter or loop binding named `name` among the children of `list`.
fn parameter_named<'a>(document: &'a Document, list: Node<'a>, name: &str) -> Option<Node<'a>> {
    let mut cursor = list.walk();
    let found = list
        .named_children(&mut cursor)
        .filter_map(|p| p.child_by_field_name("name"))
        .find(|n| strip_raw(document.text_of(*n)) == name);
    found
}

/// The binding of `name` in an `is` pattern of a condition, as in `if x is .Some(v) { v }`.
fn is_binding_in<'a>(document: &'a Document, condition: Node<'a>, name: &str) -> Option<Node<'a>> {
    if condition.kind() == "is_expression" {
        return condition.child_by_field_name("pattern").and_then(|p| pattern_binding(document, p, name));
    }
    let mut cursor = condition.walk();
    let children: Vec<Node> = condition.named_children(&mut cursor).collect();
    children.into_iter().find_map(|c| is_binding_in(document, c, name))
}

/// The identifier in `pattern` that binds `name`, if any.
fn pattern_binding<'a>(document: &'a Document, pattern: Node<'a>, name: &str) -> Option<Node<'a>> {
    match pattern.kind() {
        "identifier" => (strip_raw(document.text_of(pattern)) == name).then_some(pattern),
        "field_pattern" => match pattern.child_by_field_name("pattern") {
            Some(inner) => pattern_binding(document, inner, name),
            // The shorthand `{ set }` binds the field's own name.
            None => pattern.child_by_field_name("name").filter(|n| strip_raw(document.text_of(*n)) == name),
        },
        "struct_pattern" | "tuple_pattern" | "tuple_struct_pattern" | "or_pattern" => {
            let mut cursor = pattern.walk();
            let children: Vec<Node> = pattern.named_children(&mut cursor).collect();
            children
                .into_iter()
                .filter(|c| field_of(*c, "type").is_none())
                .find_map(|c| pattern_binding(document, c, name))
        }
        _ => None,
    }
}

/// Every identifier a pattern binds, such as `a` and `b` in `(a, .Some(b))`.
fn all_pattern_bindings<'a>(pattern: Node<'a>, out: &mut Vec<Node<'a>>) {
    match pattern.kind() {
        "identifier" => out.push(pattern),
        "field_pattern" => match pattern.child_by_field_name("pattern") {
            Some(inner) => all_pattern_bindings(inner, out),
            None => out.extend(pattern.child_by_field_name("name")),
        },
        "struct_pattern" | "tuple_pattern" | "tuple_struct_pattern" | "or_pattern" => {
            let mut cursor = pattern.walk();
            let children: Vec<Node> = pattern.named_children(&mut cursor).collect();
            for child in children {
                if field_of(child, "type").is_none() {
                    all_pattern_bindings(child, out);
                }
            }
        }
        _ => {}
    }
}

fn all_is_bindings<'a>(condition: Node<'a>, out: &mut Vec<Node<'a>>) {
    if condition.kind() == "is_expression" {
        if let Some(pattern) = condition.child_by_field_name("pattern") {
            all_pattern_bindings(pattern, out);
        }
        return;
    }
    let mut cursor = condition.walk();
    let children: Vec<Node> = condition.named_children(&mut cursor).collect();
    for child in children {
        all_is_bindings(child, out);
    }
}

fn names_in_list<'a>(list: Node<'a>, out: &mut Vec<Node<'a>>) {
    let mut cursor = list.walk();
    let children: Vec<Node> = list.named_children(&mut cursor).collect();
    out.extend(children.into_iter().filter_map(|p| p.child_by_field_name("name")));
}

/// The local bindings visible at `offset` inside `node`, innermost scope first: `let`s that end
/// before `offset`, parameters, and loop, arm and `is` bindings around it.
fn visible_locals<'a>(_document: &'a Document, node: Node<'a>, offset: usize) -> Vec<Node<'a>> {
    let mut out = Vec::new();
    let mut child = node;
    while let Some(scope) = child.parent() {
        let mut found = Vec::new();
        match scope.kind() {
            "block" | "layer_body" => {
                let mut cursor = scope.walk();
                let statements: Vec<Node> = scope.named_children(&mut cursor).collect();
                for statement in statements.iter().rev() {
                    if statement.kind() == "let_declaration" && statement.end_byte() <= offset {
                        if let Some(pattern) = statement.child_by_field_name("pattern") {
                            all_pattern_bindings(pattern, &mut found);
                        }
                    }
                }
            }
            "function_declaration" | "test_declaration" | "closure_expression" => {
                if let Some(parameters) = scope.child_by_field_name("parameters") {
                    names_in_list(parameters, &mut found);
                }
            }
            "for_expression" if field_of(child, "body").is_some() => {
                if let Some(pattern) = scope.child_by_field_name("pattern") {
                    all_pattern_bindings(pattern, &mut found);
                }
            }
            "loop_expression" if field_of(child, "body").is_some() => {
                if let Some(bindings) = scope.child_by_field_name("bindings") {
                    names_in_list(bindings, &mut found);
                }
            }
            "match_arm" if field_of(child, "value").is_some() => {
                if let Some(pattern) = scope.child_by_field_name("pattern") {
                    all_pattern_bindings(pattern, &mut found);
                }
            }
            "if_expression" | "while_expression" if field_of(child, "consequence").or(field_of(child, "body")).is_some() => {
                if let Some(condition) = scope.child_by_field_name("condition") {
                    all_is_bindings(condition, &mut found);
                }
            }
            _ => {}
        }
        out.extend(found);
        child = scope;
    }
    out
}

/// The declared type of a `let` or parameter binding, such as `u64` in `let width: u64 = 4`.
fn binding_type(document: &Document, binding: Node) -> Option<String> {
    let owner = binding.parent()?;
    let typed = match owner.kind() {
        "let_declaration" | "parameter" | "loop_binding" => owner,
        _ => return None,
    };
    typed.child_by_field_name("type").map(|t| document.text_of(t).to_string())
}

/// The type name of a local binding, from its declaration or, for an untyped `let`, its value.
fn type_of_binding(document: &Document, binding: Node, declarations: &[Declaration]) -> Option<String> {
    binding_type(document, binding)
        .or_else(|| value_type(document, binding, declarations))
        .and_then(|t| base_type_name(&t))
}

/// The type name of `field` in the struct named `type_name`.
fn field_type(declarations: &[Declaration], type_name: &str, field: &str) -> Option<String> {
    declarations
        .iter()
        .find(|d| d.kind == Kind::Field && d.owner.as_deref() == Some(type_name) && d.name == field)
        .and_then(|d| d.value_type.as_deref())
        .and_then(base_type_name)
}

/// One line of whitespace-collapsed text.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The code a hover shows for the declaration whose name is `name`, and the node that owns any
/// doc comment.
fn describe<'a>(document: &'a Document, name: Node<'a>, declarations: &[Declaration]) -> Option<(String, Node<'a>)> {
    let mut item = name;
    while matches!(item.parent()?.kind(), "scoped_identifier" | "scoped_type_identifier") {
        item = item.parent()?;
    }
    item = item.parent()?;
    let text = |n: Node| one_line(document.text_of(n));
    // Each form parses on its own, so editors can highlight it; see the fragments the grammar
    // accepts at the top of a file.
    let code = match item.kind() {
        "function_declaration" | "function_signature" => format!("{};", signature(document, item)),
        "struct_declaration" | "enum_declaration" | "service_declaration" => document.text_of(item).trim().to_string(),
        "enum_variant" => {
            let owner = item.parent().and_then(|list| list.parent()).and_then(|e| e.child_by_field_name("name"))?;
            format!("enum {} {{ {} }}", one_line(document.text_of(owner)), text(item))
        }
        "parameter" => {
            // The pass mode, `mut` or `move`, is not part of the `name: Type` form.
            let name = item.child_by_field_name("name")?;
            let ty = item.child_by_field_name("type")?;
            format!("{}: {}", document.text_of(name), one_line(document.text_of(ty)))
        }
        "layer_declaration" => {
            let end = item.child_by_field_name("body").or_else(|| item.child_by_field_name("value")).map_or(item.end_byte(), |b| b.start_byte());
            let header = one_line(&document.text[item.start_byte()..end]);
            header.trim_end_matches(&[' ', '='][..]).to_string()
        }
        "const_declaration" => {
            let full = document.text_of(item);
            if full.contains('\n') {
                let value = item.child_by_field_name("value")?;
                format!("{} = …", one_line(&document.text[item.start_byte()..value.start_byte()]).trim_end_matches(&[' ', '='][..]))
            } else {
                one_line(full).trim_end_matches(';').to_string()
            }
        }
        "field_declaration" | "loop_binding" => text(item),
        "let_declaration" => {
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
    let statement = binding.parent().filter(|p| p.kind() == "let_declaration")?;
    let mut value = statement.child_by_field_name("value")?;
    while matches!(value.kind(), "propagate_expression" | "try_expression" | "parenthesized_expression") {
        value = value.named_child(0)?;
    }
    match value.kind() {
        "struct_expression" => value.child_by_field_name("name").map(|n| document.text_of(n).to_string()),
        "call_expression" => {
            let function = value.child_by_field_name("function")?;
            let mut segments = Vec::new();
            if !dotted_segments(document, function, &mut segments) {
                return None;
            }
            let (name, prefix) = segments.split_last()?;
            let owner = prefix.last().filter(|o| o.starts_with(|c: char| c.is_ascii_uppercase()));
            declarations
                .iter()
                .find(|d| matches!(d.kind, Kind::Function | Kind::Method) && &d.name == name && d.owner.as_ref() == owner)
                .and_then(|d| d.value_type.clone())
        }
        _ => None,
    }
}

/// The name of the type a value has, for looking up its fields: `RunSpec` for `ps.RunSpec`.
/// Slices, arrays, tuples and generic library types such as `Vec<str>` have no fields here.
fn base_type_name(text: &str) -> Option<String> {
    let text = text.trim().trim_start_matches("view ").trim();
    if text.starts_with(['[', '(']) || text.contains('<') {
        return None;
    }
    text.rsplit('.').next().map(str::to_string)
}

/// Whether `node` is a name bound by a pattern in a `let`, `for`, match arm or `is`.
fn is_binding(node: Node) -> bool {
    let mut current = node;
    while let Some(parent) = current.parent() {
        match parent.kind() {
            "field_pattern" | "struct_pattern" | "tuple_pattern" | "tuple_struct_pattern" | "or_pattern" => {
                if field_of(current, "type").is_some() {
                    return false;
                }
                current = parent;
            }
            "let_declaration" | "for_expression" | "match_arm" | "is_expression" => {
                return field_of(current, "pattern").is_some();
            }
            _ => return false,
        }
    }
    false
}

/// A function's header without its body: `fn ok(rc: i32) needs { Sys } fails { Problem }`.
fn signature(document: &Document, item: Node) -> String {
    let end = item.child_by_field_name("body").map_or(item.end_byte(), |b| b.start_byte());
    let header = &document.text[item.start_byte()..end];
    header.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches(';').to_string()
}

fn collect_declarations(path: &Path, document: &Document, out: &mut Vec<Declaration>) {
    let root = document.tree.root_node();
    let mut cursor = root.walk();
    let items: Vec<Node> = root.named_children(&mut cursor).collect();
    let file_namespace = items
        .iter()
        .find(|i| i.kind() == "namespace_declaration")
        .and_then(|i| i.child_by_field_name("name"))
        .map(|n| document.text_of(n).split_whitespace().collect::<String>());
    for item in items {
        let Some(name) = item.child_by_field_name("name") else { continue };
        let segments = {
            let mut parts = Vec::new();
            dotted_segments(document, name, &mut parts);
            parts
        };
        let last = last_segment(name);
        // `fn regex.ucd.gc_mask` names its namespace; otherwise it is the file's.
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
            "function_declaration" => {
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
                    value_type: type_text("return_type"),
                    target: target(path, last),
                });
            }
            "struct_declaration" | "const_declaration" | "layer_declaration" => {
                let kind = match item.kind() {
                    "struct_declaration" => Kind::Struct,
                    "const_declaration" => Kind::Constant,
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
                    target: target(path, last),
                });
                // A struct's fields are its members.
                if let Some(body) = item.child_by_field_name("body").filter(|_| kind == Kind::Struct) {
                    let mut fields = body.walk();
                    for field in body.named_children(&mut fields).filter(|f| f.kind() == "field_declaration") {
                        let (Some(field_name), field_type) = (field.child_by_field_name("name"), field.child_by_field_name("type")) else { continue };
                        let field_type = field_type.map(|t| document.text_of(t).to_string());
                        out.push(Declaration {
                            owner: Some(struct_name.clone()),
                            name: strip_raw(document.text_of(field_name)).to_string(),
                            kind: Kind::Field,
                            detail: field_type.clone(),
                            namespace: namespace.clone(),
                            value_type: field_type,
                            target: target(path, field_name),
                        });
                    }
                }
            }
            "enum_declaration" | "service_declaration" => {
                let type_name = segments.last().cloned().unwrap_or_default();
                let (kind, member_kind) = if item.kind() == "enum_declaration" {
                    (Kind::Enum, Kind::EnumMember)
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
                    target: target(path, last),
                });
                let Some(body) = item.child_by_field_name("body") else { continue };
                let mut members = body.walk();
                for member in body.named_children(&mut members) {
                    if let Some(member_name) = member.child_by_field_name("name") {
                        out.push(Declaration {
                            owner: Some(type_name.clone()),
                            name: strip_raw(document.text_of(member_name)).to_string(),
                            kind: member_kind,
                            detail: (member.kind() == "function_signature").then(|| signature(document, member)),
                            namespace: namespace.clone(),
                            value_type: member.child_by_field_name("return_type").map(|t| document.text_of(t).to_string()),
                            target: target(path, member_name),
                        });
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

    fn workspace(files: &[(&str, &str)]) -> Workspace {
        let mut w = Workspace::new();
        for (path, text) in files {
            w.set(PathBuf::from(path), text.to_string());
        }
        w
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
    fn completes_fields_and_methods_of_a_typed_local() {
        let main = "fn f(cfg: Config) {\n    cfg.|\n}\n";
        assert_eq!(completions(&[("model.blood", MODEL), ("main.blood", main)], "main.blood"), ["load:Method", "offline:Field", "root:Field"]);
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

    /// Editors highlight a hover's code block by parsing it as a Blood file, so it must parse.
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
            let tree = Document::parse(code.to_string());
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

/// Indexes the Blood sources `bun run coverage` downloads into tree-sitter-blood/.sources and reports how
/// many plain calls resolve. Run with `cargo test -- --ignored --nocapture`.
#[cfg(test)]
mod real_sources {
    use super::*;

    #[test]
    #[ignore]
    fn plain_calls_resolve() {
        let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tree-sitter-blood/.sources");
        for project in ["thorn", "psychoscript/blood"] {
            let mut workspace = Workspace::new();
            workspace.load_dir_including_hidden(&sources.join(project));
            let (mut calls, mut resolved) = (0, 0);
            let mut unresolved: HashMap<String, usize> = HashMap::new();
            for (path, document) in &workspace.documents {
                let mut stack = vec![document.tree.root_node()];
                while let Some(node) = stack.pop() {
                    let mut cursor = node.walk();
                    stack.extend(node.named_children(&mut cursor));
                    if node.kind() != "call_expression" {
                        continue;
                    }
                    let Some(function) = node.child_by_field_name("function") else { continue };
                    if function.kind() != "identifier" {
                        continue;
                    }
                    calls += 1;
                    if workspace.definition(path, function.start_byte()).is_empty() {
                        *unresolved.entry(document.text_of(function).to_string()).or_default() += 1;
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
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tree-sitter-blood/.sources/psychoscript/blood");
        let mut workspace = Workspace::new();
        workspace.load_dir_including_hidden(&root);
        let (path, document) = workspace
            .documents
            .iter()
            .find(|(p, _)| p.ends_with("psychoscript/src/vm.blood"))
            .expect("vm.blood");
        let offset = document.text.find("vm_throw_type(").expect("a call");
        let started = std::time::Instant::now();
        let found = workspace.references(path, offset, true);
        println!("{} references in {:?}", found.len(), started.elapsed());
    }
}
