pub fn setup_tree() {
    let _ = std::fs::write("a", "b");
    let _ = tempfile::TempDir::new();
}

#[test]
fn common_helper_skipped() {
    let out = "abc";
    assert!(out.contains("a"));
    assert!(out.contains("b"));
    assert!(out.contains("c"));
}
