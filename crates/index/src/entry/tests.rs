use kiban_syntax::Parser;
use kiban_syntax::lang::Language;

use super::extract_file_entry;
use crate::IndexConfig;

fn parse_rust(source: &str) -> kiban_syntax::Tree {
    let mut parser = Parser::new();
    parser
        .set_language(&Language::Rust.grammar())
        .expect("rust grammar");
    parser.parse(source, None).expect("parse rust")
}

#[test]
fn body_only_edit_keeps_stub_hash_and_comment_edit_keeps_both() {
    let cfg = IndexConfig::default();
    let base = "pub fn compute(x: i32) -> i32 { x + 1 }";
    let body_edit = "pub fn compute(x: i32) -> i32 { x * 2 + 10 }";
    let comment_edit = "/* doc note */ pub fn compute(x: i32) -> i32 {   x + 1   }";

    let e_base = extract_file_entry(
        "src/a.rs",
        Language::Rust,
        &parse_rust(base),
        base.as_bytes(),
        &cfg,
    );
    let e_body = extract_file_entry(
        "src/a.rs",
        Language::Rust,
        &parse_rust(body_edit),
        body_edit.as_bytes(),
        &cfg,
    );
    let e_comment = extract_file_entry(
        "src/a.rs",
        Language::Rust,
        &parse_rust(comment_edit),
        comment_edit.as_bytes(),
        &cfg,
    );

    assert_ne!(
        e_base.content_hash, e_body.content_hash,
        "body edit changes content_hash"
    );
    assert_eq!(
        e_base.stub_hash, e_body.stub_hash,
        "body edit must keep stub_hash"
    );
    assert_ne!(
        e_base.dup_hash, e_body.dup_hash,
        "body edit changes dup_hash"
    );

    assert_ne!(
        e_base.content_hash, e_comment.content_hash,
        "comment edit changes content_hash"
    );
    assert_eq!(
        e_base.stub_hash, e_comment.stub_hash,
        "comment edit keeps stub_hash"
    );
    assert_eq!(
        e_base.dup_hash, e_comment.dup_hash,
        "comment and whitespace edit keeps dup_hash"
    );
}
