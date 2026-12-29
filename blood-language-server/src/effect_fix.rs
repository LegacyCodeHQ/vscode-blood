use std::ops::Range as ByteRange;

use lsp_types::{
    CodeAction, CodeActionKind, CodeActionParams, Diagnostic, DocumentChanges, NumberOrString,
    OneOf, OptionalVersionedTextDocumentIdentifier, Position, PublishDiagnosticsParams, Range,
    TextDocumentEdit, TextEdit, WorkspaceEdit,
};

use crate::analysis::Document;

pub fn effect_diagnostic(diagnostic: &Diagnostic) -> Option<(&'static str, &str)> {
    if diagnostic.source.as_deref() != Some("blood") {
        return None;
    }
    let Some(NumberOrString::String(code)) = &diagnostic.code else {
        return None;
    };
    let line = diagnostic.message.lines().next()?;
    let (row, rest, suffix) = match code.as_str() {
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
