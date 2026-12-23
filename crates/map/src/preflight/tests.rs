use kiban_index::{IndexConfig, WorkspaceIndex, extract_file_entry};
use kiban_syntax::Parser;
use kiban_syntax::lang::Language;

use super::{CacheWarmth, PreflightQuery, render_preflight_text, run_preflight};
use crate::config::{CollisionConfig, DeclaredBoundaryRule, MapConfig, PreflightConfig};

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

fn sample_workspace() -> (WorkspaceIndex, PreflightConfig) {
    let mut index = WorkspaceIndex::new();
    add_rust(
        &mut index,
        "crates/core/src/fs.rs",
        "pub fn atomic_write(path: &str, bytes: &[u8]) {}",
    );
    add_rust(
        &mut index,
        "crates/engine/src/writer.rs",
        r#"pub fn save_report() { atomic_write("r", b"ok"); }"#,
    );
    add_rust(
        &mut index,
        "crates/cli/src/cmd.rs",
        "pub fn execute_cmd() { save_report(); }",
    );
    add_rust(
        &mut index,
        "crates/cli/tests/writer_test.rs",
        "fn checks_writer() { save_report(); }",
    );
    add_rust(
        &mut index,
        "crates/isolated/src/alone.rs",
        "pub fn isolated_only() {}",
    );
    let pre_cfg = PreflightConfig {
        declared_boundaries: vec![DeclaredBoundaryRule {
            from: "crates/core".to_owned(),
            deny: vec!["crates/cli".to_owned()],
            reason: Some("core must not depend on cli".to_owned()),
        }],
        ..PreflightConfig::default()
    };
    (index, pre_cfg)
}

#[test]
fn preflight_spots_clashes_and_observed_boundaries_under_30_ms() {
    let (index, pre_cfg) = sample_workspace();
    let report = run_preflight(
        &index,
        &PreflightQuery {
            target: "crates/isolated/src/new.rs".to_owned(),
            name: "atomic_write_file".to_owned(),
            signature: Some("pub fn atomic_write_file(path: &str, data: &[u8])".to_owned()),
            snippet: None,
        },
        &MapConfig::default(),
        &CollisionConfig::default(),
        &pre_cfg,
        CacheWarmth::Warm,
        Vec::new(),
    );
    assert!(
        report
            .collisions
            .iter()
            .any(|c| c.name == "atomic_write" && c.fan_in == 1),
        "preflight must find existing atomic_write with fan-in"
    );
    assert!(
        report
            .boundary_warnings
            .iter()
            .any(|w| w.source == "observed" && w.to_module == "crates/core"),
        "observed boundary warning emitted for unseen edge"
    );
    assert!(
        report.elapsed_micros < 30_000,
        "warm preflight must stay under 30 ms, took {} us",
        report.elapsed_micros
    );
    let rendered = render_preflight_text(&report);
    assert!(
        rendered.starts_with("preflight crates/isolated/src/new.rs::atomic_write_file (warm,"),
        "text render includes preflight header: {rendered}"
    );
}

#[test]
fn preflight_reports_blast_radius_tests_and_declared_boundaries() {
    let (index, pre_cfg) = sample_workspace();
    let edit_report = run_preflight(
        &index,
        &PreflightQuery {
            target: "crates/core/src/fs.rs".to_owned(),
            name: "atomic_write".to_owned(),
            signature: None,
            snippet: Some("use kiban_cli::cmd;".to_owned()),
        },
        &MapConfig::default(),
        &CollisionConfig::default(),
        &pre_cfg,
        CacheWarmth::Warm,
        Vec::new(),
    );
    assert_eq!(
        edit_report.blast_radius.direct_callers,
        vec!["crates/engine/src/writer.rs".to_owned()],
        "direct caller listed"
    );
    assert_eq!(
        edit_report.blast_radius.indirect_callers,
        vec![
            "crates/cli/src/cmd.rs".to_owned(),
            "crates/cli/tests/writer_test.rs".to_owned(),
        ],
        "indirect callers listed"
    );
    assert_eq!(
        edit_report.blast_radius.test_files,
        vec!["crates/cli/tests/writer_test.rs".to_owned()],
        "affected test file listed"
    );
    assert!(
        edit_report
            .boundary_warnings
            .iter()
            .any(|w| w.source == "declared" && w.to_module == "crates/cli"),
        "declared boundary warning fires for crates/core -> crates/cli snippet import"
    );
}
