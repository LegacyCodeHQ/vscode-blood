use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::ops::Range as ByteRange;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use lsp_types::{
    AnnotatedTextEdit, ChangeAnnotation, CodeAction, CodeActionKind, CodeActionParams, Diagnostic,
    DocumentChanges, NumberOrString, OneOf, OptionalVersionedTextDocumentIdentifier, Position,
    PublishDiagnosticsParams, Range, TextDocumentEdit, TextEdit, WorkspaceEdit,
};

use crate::analysis::{Document, SourceEdit, Target, Workspace, dotted_names};

pub fn effect_diagnostic(diagnostic: &Diagnostic) -> Option<(&'static str, &str)> {
    if diagnostic.source.as_deref() != Some("blood") {
        return None;
    }
    let Some(NumberOrString::String(code)) = &diagnostic.code else {
        return None;
    };
    effect_message(code, diagnostic.message.lines().next()?)
}

fn effect_message<'a>(code: &str, line: &'a str) -> Option<(&'static str, &'a str)> {
    let (row, rest, suffix) = match code {
        "unhandled_failure" => (
            "fails",
            line.strip_prefix("rejected unhandled_failure: `")?,
            " is not handled here — add `",
        ),
        "service_wiring" => (
            "needs",
            line.strip_prefix("rejected service_wiring: this call needs `")?,
            ", which the enclosing definition does not hold — write `needs { ",
        ),
        _ => return None,
    };
    let (ty, tail) = rest.split_once('`')?;
    if !tail.starts_with(suffix)
        || !ty.split('.').all(|part| {
            let mut bytes = part.bytes();
            bytes
                .next()
                .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
                && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
    {
        return None;
    }
    Some((row, ty))
}

pub fn actions(
    document: &Document,
    batch: &PublishDiagnosticsParams,
    params: CodeActionParams,
) -> Vec<CodeAction> {
    if batch.version.is_none()
        || batch.version != document.version
        || params.context.only.as_ref().is_some_and(|kinds| {
            !kinds
                .iter()
                .any(|kind| kind == &CodeActionKind::QUICKFIX || kind.as_str().is_empty())
        })
    {
        return vec![];
    }
    params
        .context
        .diagnostics
        .into_iter()
        .filter_map(|diagnostic| {
            if diagnostic.range.start > params.range.end
                || diagnostic.range.end < params.range.start
                || !batch.diagnostics.iter().any(|reported| {
                    reported.range == diagnostic.range
                        && reported.message == diagnostic.message
                        && reported.code == diagnostic.code
                        && reported.source == diagnostic.source
                })
            {
                return None;
            }
            let (row, ty) = effect_diagnostic(&diagnostic)?;
            let span = diagnostic.range;
            let start = document.offset(span.start.line, span.start.character);
            let end = document.offset(span.end.line, span.end.character);
            let (offset, new_text) = effect_edit(document, start..end, row, ty)?;
            let (line, character) = document.position(offset);
            let position = Position::new(line, character);
            let edit = TextDocumentEdit {
                text_document: OptionalVersionedTextDocumentIdentifier {
                    uri: params.text_document.uri.clone(),
                    version: document.version,
                },
                edits: vec![OneOf::Left(TextEdit {
                    range: Range::new(position, position),
                    new_text,
                })],
            };
            Some(CodeAction {
                title: format!("Add {row} {{ {ty} }} to function"),
                kind: Some(CodeActionKind::QUICKFIX),
                diagnostics: Some(vec![diagnostic]),
                edit: Some(WorkspaceEdit {
                    document_changes: Some(DocumentChanges::Edits(vec![edit])),
                    ..WorkspaceEdit::default()
                }),
                ..CodeAction::default()
            })
        })
        .collect()
}

fn effect_edit(
    document: &Document,
    span: ByteRange<usize>,
    row: &str,
    ty: &str,
) -> Option<(usize, String)> {
    let (node, body) = effect_function(document, span)?;
    row_insertion(document, node, body, row, ty)
}

fn effect_function(
    document: &Document,
    span: ByteRange<usize>,
) -> Option<(tree_sitter::Node<'_>, tree_sitter::Node<'_>)> {
    if span.is_empty() {
        return None;
    }
    let mut node = document
        .tree
        .root_node()
        .descendant_for_byte_range(span.start, span.end)?;
    while node.kind() != "fn_item" {
        if matches!(node.kind(), "closure" | "test_item" | "prop_item") {
            return None;
        }
        node = node.parent()?;
    }
    // Methods and service operations may inherit their effects from an interface.
    if node.parent()?.kind() != "source_file"
        || node.has_error()
        || document.text[node.child_by_field_name("name")?.byte_range()].trim_start_matches("r#")
            == "main"
    {
        return None;
    }
    let body = node.child_by_field_name("body")?;
    if body.kind() != "block" || span.start <= body.start_byte() || span.end >= body.end_byte() {
        return None;
    }
    Some((node, body))
}

fn row_insertion(
    document: &Document,
    node: tree_sitter::Node<'_>,
    body: tree_sitter::Node<'_>,
    row: &str,
    ty: &str,
) -> Option<(usize, String)> {
    let mut cursor = node.walk();
    let clause_kind = if row == "needs" {
        "needs_clause"
    } else {
        "fails_clause"
    };
    for child in node.named_children(&mut cursor) {
        if child.kind() == clause_kind {
            let mut clause = child.walk();
            let list = child
                .named_children(&mut clause)
                .find(|node| node.kind() == "brace_list")?;
            let mut entries = list.walk();
            let last = list
                .named_children(&mut entries)
                .filter(|entry| !entry.is_extra())
                .last();
            return Some(match last {
                Some(last) => (last.end_byte(), format!(", {ty}")),
                None => (list.start_byte() + 1, format!(" {ty} ")),
            });
        }
        if matches!(child.kind(), "requires_clause" | "ensures_clause")
            || row == "needs" && child.kind() == "fails_clause"
            || child == body
        {
            let offset = child.start_byte();
            let leading = if document.text.as_bytes()[offset - 1].is_ascii_whitespace() {
                ""
            } else {
                " "
            };
            return Some((offset, format!("{leading}{row} {{ {ty} }} ")));
        }
    }
    None
}

/// Check each round in a temporary copy. Only a compiler error at a call to a
/// function whose signature we changed can add a new caller to the plan.
pub fn propagate(
    workspace: &Workspace,
    path: &Path,
    diagnostic: &Diagnostic,
    executable: &OsStr,
) -> Option<CodeAction> {
    let (row, ty) = effect_diagnostic(diagnostic)?;
    let document = workspace.document(path)?;
    let span = document.offset(
        diagnostic.range.start.line,
        diagnostic.range.start.character,
    )..document.offset(diagnostic.range.end.line, diagnostic.range.end.character);
    let (function, initial) = function_edit(path, document, span, row, ty)?;
    let root = project_root(workspace, path)?;
    let documents = workspace
        .documents_with_edits(&[])
        .into_iter()
        .filter(|(file, _)| file.starts_with(root));
    let staged = crate::stage_workspace(root, documents).ok()?;
    let mut changed_signatures = HashSet::from([function]);
    let mut edits = vec![initial];
    let mut pending = HashSet::from([path.to_owned()]);
    let deadline = Instant::now() + Duration::from_secs(20);

    for _ in 0..24 {
        for file in pending.drain() {
            if !workspace.can_edit_from(path, &file) {
                return None;
            }
            let text = workspace.document_with_edits(&file, &edits)?;
            fs::write(staged.0.join(file.strip_prefix(root).ok()?), text).ok()?;
        }
        let diagnostics = check_round(&staged.0, executable, deadline)?;
        if diagnostics.is_empty() {
            if edits.len() == 1 {
                return None;
            }
            return workspace_action(workspace, diagnostic, row, ty, edits);
        }
        let mut additions = Vec::new();
        for message in &diagnostics {
            let Some((file, offset, bare_call)) =
                compiler_site(message, root, &staged.0, &edits, row, ty)
            else {
                continue;
            };
            let Some((callee, call)) = workspace.call_at(&file, offset) else {
                continue;
            };
            if !changed_signatures.contains(&callee) {
                continue;
            }
            let document = workspace.document(&file)?;
            let width = document.text.get(offset..)?.chars().next()?.len_utf8();
            let span = offset..offset + width;
            if bare_call {
                effect_function(document, call.clone())?;
                additions.push(insertion(&file, call.end, "?".into()));
            } else if let Some((function, edit)) = function_edit(&file, document, span, row, ty) {
                changed_signatures.insert(function);
                additions.push(edit);
            }
        }
        for edit in additions {
            if !edits.contains(&edit) {
                pending.insert(edit.target.path.clone());
                edits.push(edit);
            }
        }
        if pending.is_empty() {
            return None;
        }
    }
    None
}

/// A successful check has no diagnostics. File-backed output lets us stop a
/// stalled check without waiting for it to close an output pipe.
fn check_round(staged: &Path, executable: &OsStr, deadline: Instant) -> Option<Vec<String>> {
    if Instant::now() >= deadline {
        return None;
    }
    let report = staged.join("compiler-report.json");
    let mut child = Command::new(executable)
        .arg("--db")
        .arg(staged.join("compiler-db"))
        .args(["--no-color", "--all-errors", "check", "--json"])
        .env("BLOOD_OFFLINE", "1")
        .stdout(fs::File::create(&report).ok()?)
        .stderr(Stdio::null())
        .current_dir(staged)
        .spawn()
        .ok()?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Some(Vec::new()),
            Ok(Some(_)) => {
                let mut output: serde_json::Value =
                    serde_json::from_slice(&fs::read(report).ok()?).ok()?;
                let diagnostics: Vec<String> =
                    serde_json::from_value(output.get_mut("diagnostics")?.take()).ok()?;
                return (!diagnostics.is_empty()).then_some(diagnostics);
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn project_root<'a>(workspace: &'a Workspace, path: &'a Path) -> Option<&'a Path> {
    let editor_root = workspace.validation_root(path)?;
    let ancestors = path
        .parent()?
        .ancestors()
        .take_while(|dir| dir.starts_with(editor_root));
    ancestors
        .clone()
        .filter(|dir| workspace.document(&dir.join("workspace.blood")).is_some())
        .last()
        .or_else(|| {
            ancestors
                .into_iter()
                .find(|dir| workspace.document(&dir.join("package.blood")).is_some())
        })
}

fn insertion(path: &Path, offset: usize, replacement: String) -> SourceEdit {
    SourceEdit {
        target: Target {
            path: path.to_owned(),
            start: offset,
            end: offset,
        },
        replacement,
    }
}

fn function_edit(
    path: &Path,
    document: &Document,
    span: ByteRange<usize>,
    row: &str,
    ty: &str,
) -> Option<(Target, SourceEdit)> {
    let (function, body) = effect_function(document, span)?;
    let name = *dotted_names(function.child_by_field_name("name")?)?.last()?;
    if document
        .text
        .get(name.byte_range())?
        .trim_start_matches("r#")
        == "main"
    {
        return None;
    }
    let (offset, text) = row_insertion(document, function, body, row, ty)?;
    Some((
        Target {
            path: path.to_owned(),
            start: name.start_byte(),
            end: name.end_byte(),
        },
        insertion(path, offset, text),
    ))
}

fn compiler_site(
    message: &str,
    root: &Path,
    staged: &Path,
    edits: &[SourceEdit],
    row: &str,
    ty: &str,
) -> Option<(PathBuf, usize, bool)> {
    let mut lines = message.lines();
    let first = lines.next()?.strip_prefix("[check] ")?;
    let (code, _) = first.strip_prefix("rejected ")?.split_once(": ")?;
    // When an infallible call becomes fallible, Blood first requires an explicit
    // propagation operator. Check again after adding it to see if a row is needed.
    let bare_call = row == "fails"
        && code == "unhandled_failure"
        && first
            .split_once("` raises ")
            .and_then(|(_, tail)| tail.strip_prefix('`'))
            .and_then(|tail| tail.split_once('`'))
            .is_some_and(|(raised, suffix)| raised == ty && suffix.starts_with(", which "));
    if !bare_call && effect_message(code, first) != Some((row, ty)) {
        return None;
    }
    let location = lines.find_map(|line| line.trim_start().strip_prefix("--> "))?;
    let (file, column) = location.rsplit_once(':')?;
    let (file, line) = file.rsplit_once(':')?;
    let file = Path::new(file);
    let relative = if file.is_absolute() {
        file.strip_prefix(staged).ok()?
    } else {
        file
    };
    if !relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }
    let source = fs::read_to_string(staged.join(relative)).ok()?;
    let line = line.parse::<usize>().ok()?.checked_sub(1)?;
    let column = column.parse::<usize>().ok()?.checked_sub(1)?;
    let line_start = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(i, _)| i + 1))
        .nth(line)?;
    let (column_byte, _) = source[line_start..]
        .lines()
        .next()?
        .char_indices()
        .nth(column)?;
    let offset = line_start + column_byte;
    let file = root.join(relative);
    let mut insertions: Vec<_> = edits
        .iter()
        .filter(|edit| edit.target.path == file)
        .collect();
    insertions.sort_by_key(|edit| edit.target.start);
    let mut added = 0;
    for edit in insertions {
        if offset < edit.target.start + added {
            break;
        }
        added += edit.replacement.len();
        if offset < edit.target.start + added {
            return None;
        }
    }
    Some((file, offset - added, bare_call))
}

fn workspace_action(
    workspace: &Workspace,
    diagnostic: &Diagnostic,
    row: &str,
    ty: &str,
    edits: Vec<SourceEdit>,
) -> Option<CodeAction> {
    let title = format!("Propagate {row} {{ {ty} }} to callers");
    let annotation = "propagate-effect";
    let mut files = BTreeMap::<PathBuf, Vec<_>>::new();
    for edit in edits {
        let range = crate::location(workspace, &edit.target)?.range;
        files
            .entry(edit.target.path)
            .or_default()
            .push(OneOf::Right(AnnotatedTextEdit {
                text_edit: TextEdit::new(range, edit.replacement),
                annotation_id: annotation.into(),
            }));
    }
    let mut changes = Vec::new();
    for (path, edits) in files {
        let document = workspace.document(&path)?;
        if document.version.is_none()
            && fs::read_to_string(&path).ok().as_ref() != Some(&document.text)
        {
            return None;
        }
        changes.push(TextDocumentEdit {
            text_document: OptionalVersionedTextDocumentIdentifier {
                uri: crate::uri_of(&path)?,
                version: document.version,
            },
            edits,
        });
    }
    Some(CodeAction {
        title: title.clone(),
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![diagnostic.clone()]),
        edit: Some(WorkspaceEdit {
            document_changes: Some(DocumentChanges::Edits(changes)),
            change_annotations: Some(HashMap::from([(
                annotation.into(),
                ChangeAnnotation {
                    label: title,
                    needs_confirmation: Some(true),
                    description: None,
                },
            )])),
            ..WorkspaceEdit::default()
        }),
        ..CodeAction::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserts_failure_row_after_needs_and_before_contracts() {
        let source = "fn read() -> u64 needs { Storage } requires true { load()? }";
        assert_eq!(
            insert_effect(source, "load()?", "fails", "pkg.DiskError").as_deref(),
            Some(
                "fn read() -> u64 needs { Storage } fails { pkg.DiskError } requires true { load()? }"
            ),
        );
        assert_eq!(
            insert_effect("fn read()->u64{load()?}", "load()?", "fails", "pkg.Err").as_deref(),
            Some("fn read()->u64 fails { pkg.Err } {load()?}"),
        );
    }

    #[test]
    fn inserts_needs_before_fails_and_extends_an_existing_row() {
        assert_eq!(
            insert_effect(
                "fn read() fails { Err } { Storage.read() }",
                "Storage.read()",
                "needs",
                "pkg.Storage"
            )
            .as_deref(),
            Some("fn read() needs { pkg.Storage } fails { Err } { Storage.read() }"),
        );
        assert_eq!(
            insert_effect(
                "fn read() fails { Err, } { load()? }",
                "load()?",
                "fails",
                "pkg.DiskError"
            )
            .as_deref(),
            Some("fn read() fails { Err, pkg.DiskError, } { load()? }"),
        );
    }

    #[test]
    fn skips_entry_points_and_calls_in_closures() {
        assert!(insert_effect("fn main() { load()? }", "load()?", "fails", "pkg.Err").is_none());
        assert!(
            insert_effect(
                "fn outer() { let f = || { load()? }; f() }",
                "load()?",
                "fails",
                "pkg.Err"
            )
            .is_none()
        );
    }

    #[test]
    fn only_current_compiler_diagnostics_offer_versioned_edits() {
        let mut document = Document::parse("fn read() { load()? }".into());
        document.version = Some(7);
        let params: CodeActionParams = serde_json::from_value(serde_json::json!({
            "textDocument": { "uri": "file:///main.blood" },
            "range": { "start": {"line": 0, "character": 12}, "end": {"line": 0, "character": 19} },
            "context": { "diagnostics": [{
                "range": { "start": {"line": 0, "character": 12}, "end": {"line": 0, "character": 19} },
                "source": "blood", "code": "unhandled_failure",
                "message": "rejected unhandled_failure: `pkg.Err` is not handled here — add `pkg.Err`"
            }] }
        })).unwrap();
        let mut batch = PublishDiagnosticsParams::new(
            params.text_document.uri.clone(),
            params.context.diagnostics.clone(),
            Some(6),
        );
        assert!(actions(&document, &batch, params.clone()).is_empty());
        batch.version = document.version;
        let result = actions(&document, &batch, params.clone());
        assert_eq!(result.len(), 1);
        let result = serde_json::to_value(result).unwrap();
        assert_eq!(
            result[0]["edit"]["documentChanges"][0]["textDocument"]["version"],
            7
        );
        batch.diagnostics[0].message.push_str(" old diagnostic");
        assert!(actions(&document, &batch, params).is_empty());
    }

    fn insert_effect(source: &str, expression: &str, row: &str, ty: &str) -> Option<String> {
        let document = crate::analysis::Document::parse(source.into());
        let start = source.find(expression)?;
        let (offset, text) = effect_edit(&document, start..start + expression.len(), row, ty)?;
        let mut edited = source.to_owned();
        edited.insert_str(offset, &text);
        Some(edited)
    }
}
