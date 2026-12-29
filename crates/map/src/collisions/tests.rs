use indoc::indoc;
use kiban_index::{IndexConfig, WorkspaceIndex, extract_file_entry};
use kiban_syntax::{Parser, lang::Language};
use rstest::rstest;

use super::{find_all_clashes, find_clashes_for_query, split_identifier_stems};
use crate::{
    config::{CollisionConfig, MapConfig},
    graph::ReferenceGraph,
};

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

#[rstest]
#[case::slugify_exact(
    "pub fn slugify(input: &str) -> String { String::new() }",
    "pub fn slugify(raw: &str) -> String { String::new() }",
    "slugify",
    "slugify"
)]
#[case::dedent_and_dedent_text(
    "pub fn dedent(input: &str) -> String { String::new() }",
    "pub fn dedent_text(raw: &str) -> String { String::new() }",
    "dedent",
    "dedent_text"
)]
fn distinctive_single_stem_clashes_detected_without_signature(
    #[case] left_src: &str,
    #[case] right_src: &str,
    #[case] query_name: &str,
    #[case] expected_match: &str,
) {
    let mut index = WorkspaceIndex::new();
    insert_code(
        &mut index,
        "crates/alpha/src/text.rs",
        Language::Rust,
        left_src,
    );
    insert_code(
        &mut index,
        "crates/beta/src/text.rs",
        Language::Rust,
        right_src,
    );

    let cfg = CollisionConfig::default();
    let clashes = find_all_clashes(&index, &cfg, 20);
    assert_eq!(
        clashes.len(),
        1,
        "expected one cross-module clash: {clashes:?}"
    );
    assert!(
        clashes[0].score >= 0.95,
        "distinctive single-stem clash must score >= 0.95: {:?}",
        clashes[0]
    );

    let graph = ReferenceGraph::build(&index, &MapConfig::default(), &[]);
    let hits = find_clashes_for_query(
        &index,
        &graph,
        query_name,
        None,
        Some("crates/gamma/src/text.rs"),
        &cfg,
        10,
    );
    assert!(
        hits.iter()
            .any(|hit| hit.symbol.name == expected_match && hit.score >= 0.95),
        "preflight without signature must match {expected_match:?}: {hits:?}"
    );
}

#[rstest]
#[case::short_foo("foo")]
#[case::short_bar("bar")]
#[case::short_ctx("ctx")]
#[case::short_temp("temp")]
#[case::stopword_parse("parse")]
#[case::stopword_build("build")]
#[case::stopword_format("format")]
#[case::stopword_render("render")]
fn short_generic_and_stopword_single_stems_do_not_clash(#[case] name: &str) {
    let src = format!("pub fn {name}(input: &str) {{}}");
    let mut index = WorkspaceIndex::new();
    insert_code(&mut index, "crates/alpha/src/a.rs", Language::Rust, &src);
    insert_code(&mut index, "crates/beta/src/b.rs", Language::Rust, &src);

    let cfg = CollisionConfig::default();
    let clashes = find_all_clashes(&index, &cfg, 20);
    assert!(
        clashes.is_empty(),
        "short/stopword single-stem `{name}` must not clash in map: {clashes:?}"
    );

    let graph = ReferenceGraph::build(&index, &MapConfig::default(), &[]);
    let hits = find_clashes_for_query(
        &index,
        &graph,
        name,
        None,
        Some("crates/gamma/src/c.rs"),
        &cfg,
        10,
    );
    assert!(
        hits.is_empty(),
        "short/stopword `{name}` must not clash in preflight without signature: {hits:?}"
    );
}

#[test]
fn deduplicates_identical_clash_pairs_in_canonical_order() {
    let src = "pub fn slugify(input: &str) -> String { String::new() }";
    let mut parser = Parser::new();
    parser
        .set_language(&Language::Rust.grammar())
        .expect("rust grammar");
    let tree = parser.parse(src, None).expect("parse rust");

    let beta_entry = extract_file_entry(
        "crates/beta/src/text.rs",
        Language::Rust,
        &tree,
        src.as_bytes(),
        &IndexConfig::default(),
    );
    let mut alpha_entry = extract_file_entry(
        "crates/alpha/src/text.rs",
        Language::Rust,
        &tree,
        src.as_bytes(),
        &IndexConfig::default(),
    );
    // Simulate a duplicate symbol extracted at the same path/line/name.
    let dup_sym = alpha_entry.symbols[0].clone();
    alpha_entry.symbols.push(dup_sym);

    let mut index = WorkspaceIndex::new();
    let _ = index.upsert_entry(beta_entry);
    let _ = index.upsert_entry(alpha_entry);

    let clashes = find_all_clashes(&index, &CollisionConfig::default(), 20);
    assert_eq!(
        clashes.len(),
        1,
        "identical clash pairs must be deduplicated: {clashes:?}"
    );
    assert_eq!(
        (
            clashes[0].left_path.as_str(),
            clashes[0].right_path.as_str(),
        ),
        ("crates/alpha/src/text.rs", "crates/beta/src/text.rs"),
        "clash pair must be canonically ordered by path/line/name"
    );
}
