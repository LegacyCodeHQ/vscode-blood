use lsp_types::{FoldingRange, FoldingRangeKind};

use crate::analysis::Document;

/// Fold delimiter pairs and consecutive lines of comments, following the parse tree.
pub fn ranges(document: &Document) -> Vec<FoldingRange> {
    let mut ranges = Vec::new();
    let mut comments = Vec::new();
    let mut pending = vec![document.tree.root_node()];
    while let Some(node) = pending.pop() {
        if matches!(node.kind(), "line_comment" | "doc_comment") {
            let position = node.start_position();
            let prefix = &document.text[node.start_byte() - position.column..node.start_byte()];
            if prefix.bytes().all(|byte| matches!(byte, b' ' | b'\t')) {
                comments.push(position.row as u32);
            }
        }

        let mut cursor = node.walk();
        let mut delimiters = Vec::new();
        for child in node.children(&mut cursor) {
            if child.is_named() {
                pending.push(child);
                continue;
            }
            if node.is_error() || child.is_missing() {
                continue;
            }
            let line = child.start_position().row as u32;
            match child.kind() {
                "{" => delimiters.push(("}", line)),
                "[" => delimiters.push(("]", line)),
                "(" => delimiters.push((")", line)),
                "}" | "]" | ")" => {
                    if let Some((closer, start)) = delimiters.pop() {
                        if closer == child.kind() {
                            push_range(&mut ranges, start, line, None);
                        } else {
                            delimiters.clear();
                        }
                    }
                }
                _ => {}
            }
        }
    }

    comments.sort_unstable();
    for run in comments.chunk_by(|a, b| *a + 1 == *b) {
        push_range(&mut ranges, run[0], run[run.len() - 1], Some(FoldingRangeKind::Comment));
    }
    ranges.sort_unstable_by_key(|range| (range.start_line, range.end_line, range.kind.is_some()));
    ranges.dedup();
    ranges.truncate(4096);
    ranges
}

fn push_range(ranges: &mut Vec<FoldingRange>, start_line: u32, end_line: u32, kind: Option<FoldingRangeKind>) {
    if start_line < end_line {
        ranges.push(FoldingRange {
            start_line,
            end_line,
            kind,
            start_character: None,
            end_character: None,
            collapsed_text: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_nested_delimiters_and_standalone_comments() {
        let source = r#"/// Docs with a [
/// second line
fn count(
    n: i32,
) -> i32 {
    let message = "["
    let values = [
        n, // trailing comment
    ]
    // standalone
    // comments
    n
}
"#;
        let document = Document::parse(source.into());
        let folds: Vec<_> = ranges(&document).into_iter()
            .map(|range| (range.start_line, range.end_line, range.kind))
            .collect();
        assert_eq!(folds, [
            (0, 1, Some(FoldingRangeKind::Comment)),
            (2, 4, None),
            (4, 12, None),
            (6, 8, None),
            (9, 10, Some(FoldingRangeKind::Comment)),
        ]);
    }
}
