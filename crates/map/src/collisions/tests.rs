use indoc::indoc;
use kiban_index::{IndexConfig, WorkspaceIndex, extract_file_entry};
use kiban_syntax::Parser;
use kiban_syntax::lang::Language;

use super::{find_all_clashes, find_clashes_for_query, split_identifier_stems};
use crate::config::{CollisionConfig, MapConfig};
use crate::graph::ReferenceGraph;

fn insert_code(index: &mut WorkspaceIndex, path: &str, lang: Language, src: &str) {
    let mut parser = Parser::new();
    parser.set_language(&lang.grammar()).expect("grammar");
    let tree = parser.parse(src, None).expect("parse");
    let entry = extract_file_entry(path, lang, &tree, src.as_bytes(), &IndexConfig::default());
    let _ = index.upsert_entry(entry);
}

#[test]
fn splits_cross_case_identifiers_and_spots_helper_clashes() {
    assert_eq!(
        split_identifier_stems("validateToken"),
        vec!["validate", "token"],
        "camelCase split"
    );
    assert_eq!(
        split_identifier_stems("HTTPServerConfig"),
        vec!["http", "server", "config"],
        "acronym split"
    );

    let mut index = WorkspaceIndex::new();
    insert_code(
        &mut index,
        "crates/auth/src/verify.ts",
        Language::TypeScript,
        "export function validateToken(token: string, audience: string) { return true; }",
    );
    insert_code(
        &mut index,
        "crates/core/src/fs.rs",
        Language::Rust,
        indoc! {r"
            pub fn atomic_write(path: &str, bytes: &[u8]) {}
            pub fn parent_dir(path: &str) {}
            pub fn is_test_path(path: &str) -> bool { false }
            pub fn new() {}
        "},
    );
    insert_code(
        &mut index,
        "crates/engine/src/io.rs",
        Language::Rust,
        indoc! {r"
            pub fn atomic_write_text(path: &str, text: &str) {}
            pub fn parent_dir(path: &str) {}
            pub fn is_test_file_path(path: &str) -> bool { false }
            pub fn validate_token(tok: &str, aud: &str) -> bool { true }
            pub fn new() {}
        "},
    );

    let cfg = CollisionConfig::default();
    let clashes = find_all_clashes(&index, &cfg, 20);

    assert!(
        clashes.iter().any(|c| {
            (c.left_name == "validateToken" && c.right_name == "validate_token")
                || (c.left_name == "validate_token" && c.right_name == "validateToken")
        }),
        "cross-case validateToken / validate_token must clash: {clashes:?}"
    );
    assert!(
        clashes.iter().any(|c| {
            (c.left_name == "atomic_write" && c.right_name == "atomic_write_text")
                || (c.left_name == "atomic_write_text" && c.right_name == "atomic_write")
        }),
        "atomic_write / atomic_write_text must clash: {clashes:?}"
    );
    assert!(
        clashes.iter().any(|c| {
            (c.left_name == "is_test_path" && c.right_name == "is_test_file_path")
                || (c.left_name == "is_test_file_path" && c.right_name == "is_test_path")
        }),
        "is_test_path / is_test_file_path must clash: {clashes:?}"
    );
    assert!(
        clashes
            .iter()
            .any(|c| c.left_name == "parent_dir" && c.right_name == "parent_dir"),
        "duplicate parent_dir across crates must clash: {clashes:?}"
    );
    assert!(
        !clashes
            .iter()
            .any(|c| c.left_name == "new" || c.right_name == "new"),
        "generic stopword new() must stay silent"
    );

    // Allow list skips named symbols.
    let allow_cfg = CollisionConfig {
        allow: vec!["parent_dir".to_owned()],
        ..CollisionConfig::default()
    };
    let graph = ReferenceGraph::build(&index, &MapConfig::default(), &[]);
    let hits = find_clashes_for_query(
        &index,
        &graph,
        "parent_dir",
        None,
        Some("crates/cli/src/new.rs"),
        &allow_cfg,
        10,
    );
    assert!(hits.is_empty(), "allowed symbol must stay silent");
}
