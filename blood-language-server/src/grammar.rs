use tree_sitter_language::LanguageFn;

unsafe extern "C" {
    fn tree_sitter_blood() -> *const ();
}

// The vendored parser exports the standard Tree-sitter language entry point.
pub const LANGUAGE: LanguageFn = unsafe { LanguageFn::from_raw(tree_sitter_blood) };

pub const HIGHLIGHTS: &str = include_str!("../vendor/anomaly-blood/highlights.scm");

#[cfg(test)]
pub fn legacy_test_sources() -> std::path::PathBuf {
    std::env::var_os("BLOOD_LEGACY_TEST_SOURCES")
        .map(std::path::PathBuf::from)
        .expect("set BLOOD_LEGACY_TEST_SOURCES to the folder containing thorn and psychoscript")
}

#[cfg(test)]
mod tests {
    use tree_sitter::Parser;

    use super::LANGUAGE;

    #[test]
    fn parses_canonical_constructs_fixed_upstream() {
        let source = r#"
priv fn parser_parity() {
  let assert .Some(n) = found
  let applied = Option.None<Vec<u64>>
  let closure = twice(1) |x: u64| x + 1
  let separated = f<
    u64
    str
  >(x)
  foo(a < f<T>(), g<U>(), y > (z))
}
"#;
        let mut parser = Parser::new();
        parser.set_language(&LANGUAGE.into()).expect("Blood grammar loads");
        let tree = parser.parse(source, None).expect("parsing returns a tree");
        let root = tree.root_node();
        assert!(!root.has_error(), "canonical Blood syntax did not parse: {}", root.to_sexp());
        let sexp = root.to_sexp();
        assert!(sexp.contains("(applied_expr"), "generic-applied value was not recognized: {sexp}");
        assert!(sexp.contains("(call_block_expr"), "typed trailing closure was not recognized: {sexp}");
    }

    #[test]
    fn parses_dotted_tagged_strings_with_interpolation() {
        let source = r#"fn render(x: u64) { http.html"<p>$x</p>" }"#;
        let mut parser = Parser::new();
        parser.set_language(&LANGUAGE.into()).expect("Blood grammar loads");
        let tree = parser.parse(source, None).expect("parsing returns a tree");
        let sexp = tree.root_node().to_sexp();
        assert!(!tree.root_node().has_error(), "{sexp}");
        assert!(sexp.contains("(tagged_string"), "{sexp}");
        assert!(sexp.contains("(interpolation_name"), "{sexp}");
    }
}
