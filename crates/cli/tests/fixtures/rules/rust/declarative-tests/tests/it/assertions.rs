#[rstest]
fn rstest_contains_chain() {
    let out = "abc";
    assert!(out.contains("a"));
    assert!(out.contains("b"));
    assert!(out.contains("c"));
}

#[tokio::test(flavor = "multi_thread")]
async fn async_contains_chain() {
    let out = "abc";
    std::assert!(!out.contains("x"));
    core::assert!(out.contains("a"));
    assert!(out.contains("b"));
}

#[test]
fn two_contains_and_message_literal_ok() {
    let out = "ab";
    assert!(out.contains("a"));
    assert!(out.contains("b"));
    assert!(!out.is_empty(), "expected out.contains(c) to hold");
}

fn integration_helper() {
    let _ = fs::write("spec.txt", "data");
}
