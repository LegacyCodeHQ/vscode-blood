//! Semantic tokens: syntax colors for editors that do not run Tree-sitter, such as VS Code.
//!
//! The grammar's highlight query decides what each piece of code is, so every editor colors Blood
//! the same way. Its capture names map to the standard LSP token types below.

use lsp_types::{SemanticToken, SemanticTokenModifier, SemanticTokenType, SemanticTokensLegend};
use tree_sitter::{Query, QueryCursor, StreamingIterator};

use crate::analysis::Document;

/// The token types the server reports, in legend order.
const TYPES: &[SemanticTokenType] = &[
    SemanticTokenType::KEYWORD,
    SemanticTokenType::COMMENT,
    SemanticTokenType::STRING,
    SemanticTokenType::NUMBER,
    SemanticTokenType::OPERATOR,
    SemanticTokenType::FUNCTION,
    SemanticTokenType::METHOD,
    SemanticTokenType::TYPE,
    SemanticTokenType::ENUM_MEMBER,
    SemanticTokenType::NAMESPACE,
    SemanticTokenType::VARIABLE,
    SemanticTokenType::PARAMETER,
    SemanticTokenType::PROPERTY,
    SemanticTokenType::DECORATOR,
];

/// The token modifiers the server reports, in legend order; each is one bit.
const MODIFIERS: &[SemanticTokenModifier] = &[
    SemanticTokenModifier::DOCUMENTATION,
    SemanticTokenModifier::DEFAULT_LIBRARY,
    SemanticTokenModifier::READONLY,
];

pub fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend { token_types: TYPES.to_vec(), token_modifiers: MODIFIERS.to_vec() }
}

fn type_index(kind: SemanticTokenType) -> u32 {
    TYPES.iter().position(|t| *t == kind).expect("the type is in the legend") as u32
}

fn modifier_bit(modifier: SemanticTokenModifier) -> u32 {
    1 << MODIFIERS.iter().position(|m| *m == modifier).expect("the modifier is in the legend")
}

/// The token type and modifier bits for a capture name, or None for captures with no token, such
/// as punctuation, which editors color well enough by themselves.
fn token_for(capture: &str) -> Option<(u32, u32)> {
    use SemanticTokenModifier as M;
    use SemanticTokenType as T;
    let (kind, modifiers) = match capture {
        "keyword.operator" => (T::KEYWORD, 0),
        c if c == "keyword" || c.starts_with("keyword.") => (T::KEYWORD, 0),
        "boolean" => (T::KEYWORD, 0),
        "comment.doc" => (T::COMMENT, modifier_bit(M::DOCUMENTATION)),
        "comment" => (T::COMMENT, 0),
        "string" | "string.special" | "string.special.symbol" | "string.escape" | "character" => (T::STRING, 0),
        "number" | "number.float" => (T::NUMBER, 0),
        "operator" => (T::OPERATOR, 0),
        "function" | "function.call" => (T::FUNCTION, 0),
        "function.method.call" => (T::METHOD, 0),
        "type" => (T::TYPE, 0),
        "type.builtin" => (T::TYPE, modifier_bit(M::DEFAULT_LIBRARY)),
        // Variants: `.None`, `Option.Some`, and the names in variant patterns.
        "constructor" | "variant" => (T::ENUM_MEMBER, 0),
        "module" => (T::NAMESPACE, 0),
        "constant" => (T::VARIABLE, modifier_bit(M::READONLY)),
        "variable" => (T::VARIABLE, 0),
        "variable.builtin" | "variable.special" => (T::VARIABLE, modifier_bit(M::DEFAULT_LIBRARY)),
        "variable.parameter" => (T::PARAMETER, 0),
        "property" => (T::PROPERTY, 0),
        "attribute" => (T::DECORATOR, 0),
        _ => return None,
    };
    Some((type_index(kind), modifiers))
}

/// The grammar's highlight query, compiled once.
pub struct Highlights {
    query: Query,
    /// The token for each capture index of the query.
    tokens: Vec<Option<(u32, u32)>>,
}

impl Highlights {
    pub fn new() -> Highlights {
        let source = format!("{}\n{}", crate::grammar::HIGHLIGHTS, LSP_CAPTURES);
        let query = Query::new(&crate::grammar::LANGUAGE.into(), &source)
            .expect("the grammar's highlight query compiles");
        let tokens = query.capture_names().iter().map(|name| token_for(name)).collect();
        Highlights { query, tokens }
    }

    /// The document's tokens, encoded relative to each other as LSP requires.
    pub fn tokens(&self, document: &Document) -> Vec<SemanticToken> {
        let text = document.text.as_bytes();
        // Every capture, as (start, end, pattern, token).
        let mut captures = Vec::new();
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(&self.query, document.tree.root_node(), text);
        while let Some(found) = matches.next() {
            for capture in found.captures() {
                if let Some(token) = self.tokens[capture.index as usize] {
                    let range = capture.node.byte_range();
                    captures.push((range.start, range.end, found.pattern_index, token));
                }
            }
        }
        // Paint each byte with its token: larger nodes first so the nodes inside them show
        // through, and for the same node, later patterns over earlier ones, as Tree-sitter's
        // highlighter does.
        captures.sort_by_key(|&(start, end, pattern, _)| (std::cmp::Reverse(end - start), pattern));
        let mut paint: Vec<Option<(u32, u32)>> = vec![None; text.len()];
        for (start, end, _, token) in captures {
            paint[start..end].fill(Some(token));
        }
        encode(document, &paint)
    }
}

// Keep the standalone server's token distinctions where the editor query uses
// fewer categories. Later patterns override upstream captures on the same node.
const LSP_CAPTURES: &str = r#"
  (needs_clause (brace_list [(identifier) (raw_identifier)] @type))
  (fails_clause (brace_list [(identifier) (raw_identifier)] @type))
  (member_expr object: (primary (path (path_segment [(identifier) (raw_identifier)] @variable))))
  (call_expr function: (member_expr property: [(identifier) (raw_identifier)] @function.method.call))
  (generic_call_expr function: (member_expr property: [(identifier) (raw_identifier)] @function.method.call))
  ((primary (path (path_segment [(identifier) (raw_identifier)] @constant)))
    (#match? @constant "^(r#)?[A-Z][A-Z0-9_]*$"))
"#;

/// Turns runs of equally painted bytes into LSP tokens, split at line ends, since a token may
/// not span lines.
fn encode(document: &Document, paint: &[Option<(u32, u32)>]) -> Vec<SemanticToken> {
    let text = &document.text;
    let mut tokens = Vec::new();
    let (mut previous_line, mut previous_start) = (0, 0);
    let mut start = 0;
    while start < paint.len() {
        let Some(token) = paint[start] else {
            start += 1;
            continue;
        };
        let mut end = start;
        while end < paint.len() && paint[end] == Some(token) && text.as_bytes()[end] != b'\n' {
            end += 1;
        }
        if end > start && !text[start..end].trim().is_empty() {
            let (line, column) = document.position(start);
            let length: usize = text[start..end].chars().map(char::len_utf16).sum();
            let delta_line = line - previous_line;
            let delta_start = if delta_line == 0 { column - previous_start } else { column };
            tokens.push(SemanticToken {
                delta_line,
                delta_start,
                length: length as u32,
                token_type: token.0,
                token_modifiers_bitset: token.1,
            });
            (previous_line, previous_start) = (line, column);
        }
        start = end.max(start + 1);
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decodes tokens into (line, column, text, type, modifiers) for readable assertions.
    fn decoded(source: &str) -> Vec<(u32, u32, String, String, Vec<String>)> {
        let document = Document::parse(source.to_string());
        let lines: Vec<&str> = source.split('\n').collect();
        let (mut line, mut column) = (0, 0);
        Highlights::new()
            .tokens(&document)
            .into_iter()
            .map(|t| {
                if t.delta_line > 0 {
                    column = 0;
                }
                line += t.delta_line;
                column += t.delta_start;
                let units: Vec<u16> = lines[line as usize].encode_utf16().collect();
                let text = String::from_utf16(&units[column as usize..(column + t.length) as usize]).unwrap();
                let modifiers = MODIFIERS
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| t.token_modifiers_bitset & (1 << i) != 0)
                    .map(|(_, m)| m.as_str().to_string())
                    .collect();
                (line, column, text, TYPES[t.token_type as usize].as_str().to_string(), modifiers)
            })
            .collect()
    }

    fn kind_of(tokens: &[(u32, u32, String, String, Vec<String>)], text: &str) -> String {
        let found: Vec<_> = tokens.iter().filter(|t| t.2 == text).collect();
        assert!(!found.is_empty(), "no token {text:?} in {tokens:?}");
        let (_, _, _, kind, modifiers) = found[0];
        if modifiers.is_empty() { kind.clone() } else { format!("{kind}.{}", modifiers.join(".")) }
    }

    #[test]
    fn colors_declarations_calls_and_literals() {
        let tokens = decoded(
            "namespace thorn;\n\
             /// Doubles it.\n\
             fn twice(n: i32) -> i32 needs { Sys } {\n\
             \x20   let s = \"x\" // note\n\
             \x20   return std.math.max(n * 2, MAX_ROWS)\n\
             }\n",
        );
        assert_eq!(kind_of(&tokens, "namespace"), "keyword");
        assert_eq!(kind_of(&tokens, "/// Doubles it."), "comment.documentation");
        assert_eq!(kind_of(&tokens, "fn"), "keyword");
        assert_eq!(kind_of(&tokens, "twice"), "function");
        assert_eq!(kind_of(&tokens, "n"), "parameter");
        assert_eq!(kind_of(&tokens, "i32"), "type.defaultLibrary");
        assert_eq!(kind_of(&tokens, "Sys"), "type");
        assert_eq!(kind_of(&tokens, "\"x\""), "string");
        assert_eq!(kind_of(&tokens, "// note"), "comment");
        assert_eq!(kind_of(&tokens, "return"), "keyword");
        // A qualified call distinguishes the object from its function.
        assert_eq!(kind_of(&tokens, "std"), "variable");
        assert_eq!(kind_of(&tokens, "max"), "method");
        assert_eq!(kind_of(&tokens, "2"), "number");
        assert_eq!(kind_of(&tokens, "MAX_ROWS"), "variable.readonly");
    }

    #[test]
    fn colors_the_final_segment_of_a_dotted_function_name() {
        let tokens = decoded("fn Point.map<T>(p: Point, f: T) -> T { f }\n");
        assert_eq!(kind_of(&tokens, "Point"), "type");
        assert_eq!(kind_of(&tokens, "map"), "function");
    }

    #[test]
    fn tokens_count_utf16_columns_and_do_not_cross_lines() {
        // `é` is one UTF-16 unit but two bytes; the triple-quoted string spans three lines.
        let tokens = decoded("fn f() {\n    let s = \"é\" ; let t = \"\"\"\nab\n\"\"\"\n}\n");
        // The second `let` is at UTF-16 column 18, though at byte 19.
        assert!(tokens.contains(&(1, 18, "let".to_string(), "keyword".to_string(), vec![])), "{tokens:?}");
        let strings: Vec<_> = tokens.iter().filter(|t| t.3 == "string").map(|t| (t.0, t.2.clone())).collect();
        assert_eq!(strings, vec![(1, "\"é\"".to_string()), (1, "\"\"\"".to_string()), (2, "ab".to_string()), (3, "\"\"\"".to_string())]);
    }

    #[test]
    fn every_capture_in_the_query_has_a_token_type_or_is_punctuation() {
        let highlights = Highlights::new();
        for name in highlights.query.capture_names() {
            assert!(
                name.is_empty() || name.starts_with("punctuation") || token_for(name).is_some(),
                "capture @{name} has no token type"
            );
        }
    }

    /// Colors the historical Blood corpus and reports the slowest file.
    #[test]
    #[ignore]
    fn colors_every_real_file() {
        let root = crate::grammar::legacy_test_sources();
        let highlights = Highlights::new();
        let (mut files, mut tokens, mut slowest) = (0, 0, (std::time::Duration::ZERO, String::new()));
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "blood") {
                    let document = Document::parse(std::fs::read_to_string(&path).unwrap());
                    let started = std::time::Instant::now();
                    tokens += highlights.tokens(&document).len();
                    let took = started.elapsed();
                    if took > slowest.0 {
                        slowest = (took, format!("{} ({} bytes)", path.display(), document.text.len()));
                    }
                    files += 1;
                }
            }
        }
        assert!(files > 0, "no Blood files in BLOOD_LEGACY_TEST_SOURCES");
        println!("{files} files, {tokens} tokens; slowest {:?}: {}", slowest.0, slowest.1);
    }
}
