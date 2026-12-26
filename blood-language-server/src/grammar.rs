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
