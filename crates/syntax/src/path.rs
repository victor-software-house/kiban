//! Shared test-path checks for all built-in languages.

use std::path::Path;

/// Returns `true` when `rel_path` sits in a test, bench, or example path.
#[must_use]
pub fn is_test_path(rel_path: &str) -> bool {
    let lower = rel_path.to_ascii_lowercase();
    let leaf = lower.rsplit_once('/').map_or(lower.as_str(), |(_, f)| f);
    let is_py_ext = Path::new(leaf)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("py"));
    lower.starts_with("tests/")
        || lower.contains("/tests/")
        || lower.starts_with("benches/")
        || lower.contains("/benches/")
        || lower.starts_with("examples/")
        || lower.contains("/examples/")
        || lower.starts_with("__tests__/")
        || lower.contains("/__tests__/")
        || leaf == "tests.rs"
        || leaf.ends_with("_test.go")
        || leaf.ends_with(".test.ts")
        || leaf.ends_with(".test.tsx")
        || leaf.ends_with(".spec.ts")
        || leaf.ends_with(".spec.tsx")
        || leaf.ends_with("tests.swift")
        || (leaf.starts_with("test_") && is_py_ext)
        || leaf.ends_with("_test.py")
        || leaf == "conftest.py"
}

#[cfg(test)]
mod tests {
    use super::is_test_path;

    #[test]
    fn classifies_test_and_prod_paths() {
        assert!(is_test_path("tests/it/main.rs"), "tests dir is test");
        assert!(is_test_path("crates/cli/src/tests.rs"), "tests.rs is test");
        assert!(is_test_path("pkg/foo_test.go"), "Go test is test");
        assert!(is_test_path("src/app.spec.tsx"), "TSX spec is test");
        assert!(is_test_path("Sources/AppTests.swift"), "Swift test is test");
        assert!(is_test_path("pkg/test_orders.py"), "pytest prefix is test");
        assert!(is_test_path("pkg/orders_test.py"), "pytest suffix is test");
        assert!(is_test_path("conftest.py"), "pytest conftest is test");
        assert!(!is_test_path("pkg/orders.py"), "regular py module is prod");
        assert!(!is_test_path("crates/core/src/lib.rs"), "lib.rs is prod");
    }
}
