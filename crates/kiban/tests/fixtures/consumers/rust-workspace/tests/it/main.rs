#[test]
fn consumer_greeting_matches() {
    assert_eq!(consumer_rust_demo::greeting(), r#"hello "consumer""#);
}
