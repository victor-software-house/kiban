use indoc::indoc;
use kiban_index::{IndexConfig, WorkspaceIndex, extract_file_entry};
use kiban_syntax::{Parser, lang::Language};

use super::{MapQuery, build_map_report, count_tokens, render_map_text};
use crate::config::{CollisionConfig, MapConfig, TokenCounterMode};

fn add_rust(index: &mut WorkspaceIndex, path: &str, src: &str) {
    let mut parser = Parser::new();
    parser
        .set_language(&Language::Rust.grammar())
        .expect("rust grammar");
    let tree = parser.parse(src, None).expect("parse rust");
    let entry = extract_file_entry(
        path,
        Language::Rust,
        &tree,
        src.as_bytes(),
        &IndexConfig::default(),
    );
    let _ = index.upsert_entry(entry);
}

fn sample_index() -> WorkspaceIndex {
    let mut index = WorkspaceIndex::new();
    add_rust(
        &mut index,
        "crates/core/src/fs.rs",
        indoc! {r"
            pub fn atomic_write(path: &str, bytes: &[u8]) {}
            fn private_helper() {}
        "},
    );
    add_rust(
        &mut index,
        "crates/engine/src/handler.rs",
        r#"pub fn run_handler() { atomic_write("a", b"x"); }"#,
    );
    add_rust(
        &mut index,
        "crates/cli/src/cmd.rs",
        r#"pub fn run_cli() { atomic_write("b", b"y"); }"#,
    );
    add_rust(
        &mut index,
        "crates/unused/src/other.rs",
        indoc! {r"
            pub fn unused_widget_one() {}
            pub fn unused_widget_two() {}
        "},
    );
    index
}

#[test]
fn token_cap_and_shared_utility_hotspots_work() {
    let index = sample_index();
    let map_cfg = MapConfig::default();
    let col_cfg = CollisionConfig::default();

    let report = build_map_report(
        &index,
        &map_cfg,
        &col_cfg,
        &MapQuery {
            tokens: Some(40),
            include_hotspots: true,
            ..MapQuery::default()
        },
    );
    let text = render_map_text(&report);
    assert!(
        count_tokens(&text, map_cfg.token_mode) <= 40,
        "rendered map must fit within 40-token cap"
    );

    let full = build_map_report(
        &index,
        &map_cfg,
        &col_cfg,
        &MapQuery {
            tokens: Some(2048),
            include_hotspots: true,
            ..MapQuery::default()
        },
    );
    assert!(
        full.hotspots
            .iter()
            .any(|h| h.symbol.name == "atomic_write" && h.callers == 2),
        "Shared Utility Hotspots lists atomic_write with 2 callers"
    );
    assert!(
        count_tokens("pub fn foo(x: i32)", TokenCounterMode::WordSymbol) >= 6,
        "word/symbol token mode counts identifiers and punctuation"
    );
}

#[test]
fn file_context_and_module_api_filter_unrelated_and_private_symbols() {
    let index = sample_index();
    let map_cfg = MapConfig::default();
    let col_cfg = CollisionConfig::default();

    let ctx = build_map_report(
        &index,
        &map_cfg,
        &col_cfg,
        &MapQuery {
            file_context: Some("crates/engine/src/handler.rs".to_owned()),
            ..MapQuery::default()
        },
    );
    assert!(
        ctx.files
            .iter()
            .any(|f| f.rank.path == "crates/core/src/fs.rs"),
        "file context includes referenced file"
    );
    assert!(
        !ctx.files
            .iter()
            .any(|f| f.rank.path == "crates/unused/src/other.rs"),
        "file context excludes unused file"
    );

    let api = build_map_report(
        &index,
        &map_cfg,
        &col_cfg,
        &MapQuery {
            module_api: Some("crates/core".to_owned()),
            ..MapQuery::default()
        },
    );
    assert_eq!(api.files.len(), 1, "only crates/core files included");
    let syms = &api.files.first().expect("core file").symbols;
    assert!(
        syms.iter().any(|s| s.symbol.name == "atomic_write"),
        "public function included"
    );
    assert!(
        !syms.iter().any(|s| s.symbol.name == "private_helper"),
        "private function excluded from module API"
    );
}
