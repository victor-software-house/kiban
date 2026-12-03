use std::process::ExitCode;

use insta::assert_snapshot;
use kiban::cli;
use kiban::core::cache::CacheMode;
use kiban::core::pack::BuiltinPackSource;
use kiban::engine::engine::{CheckOptions, run_check};
use kiban::engine::files::FileScope;
use kiban::luau::sandbox::evaluate_plan;
use kiban::syntax::Parser;
use kiban::syntax::lang::Language;

use crate::common::{Suite, check_dir, fixture_dir, render_diagnostics};

#[test]
fn all_ten_static_grammars_parse_cleanly() {
    let samples: [(Language, &str); 10] = [
        (Language::Rust, "pub fn answer() -> usize { 42 }"),
        (Language::Bash, "echo ok"),
        (Language::Nix, "{ pkgs }: pkgs.hello"),
        (Language::Toml, "name = 'kiban'"),
        (Language::Yaml, "name: CI"),
        (Language::Luau, "local x: number = 1"),
        (Language::Swift, "let value: Int = 1"),
        (Language::Go, "package main"),
        (Language::TypeScript, "export const x: number = 1;"),
        (Language::Tsx, "export const El = () => <div />;"),
    ];

    let mut parser = Parser::new();
    for (lang, src) in samples {
        parser
            .set_language(&lang.grammar())
            .expect("static grammar must load cleanly");
        let tree = parser
            .parse(src, None)
            .expect("static grammar must produce a tree");
        assert!(
            !tree.root_node().has_error(),
            "sample for {} must parse without syntax errors",
            lang.as_key()
        );
    }
}

#[test]
fn evaluates_rust_rules_custom_rules_suppressions_and_generated_exclusions() {
    let report = check_dir(&fixture_dir("rules/rust/core")).expect("rules/rust/core must check");
    assert_snapshot!(
        "rust_core_diagnostics",
        render_diagnostics(&report.diagnostics)
    );
}

#[test]
fn incremental_blake3_cache_hits_and_invalidates_on_config_change() {
    let fixture = fixture_dir("rules/rust/core");
    let suite = Suite::new("cache").expect("must create temp suite");
    let scenario = suite.scenario("blake3").expect("must create temp scenario");
    let mut plan =
        evaluate_plan(&fixture, &BuiltinPackSource).expect("rules/rust/core plan must evaluate");

    let opts = CheckOptions {
        scope: FileScope::All,
        cache_mode: CacheMode::Enabled,
        cache_file: Some(scenario.cache_file()),
        selectors: Vec::new(),
    };

    let first = run_check(&fixture, &plan, &opts).expect("first run must succeed");
    assert_eq!(first.cache_hits, 0, "cold run must have zero cache hits");

    let second = run_check(&fixture, &plan, &opts).expect("second run must succeed");
    assert_eq!(
        second.cache_hits, first.files_scanned,
        "warm run must serve every file from incremental BLAKE3 cache"
    );
    assert_eq!(
        second.diagnostics, first.diagnostics,
        "cached diagnostics must match fresh run exactly"
    );

    plan.config_digest = "changed-config-digest".to_owned();
    let invalidated = run_check(&fixture, &plan, &opts).expect("invalidated run must succeed");
    assert_eq!(
        invalidated.cache_hits, 0,
        "changing config_digest must invalidate every cached entry"
    );
}

#[test]
fn detects_parent_require_in_luau_via_treesitter() {
    let report = check_dir(&fixture_dir("rules/luau/parent-require"))
        .expect("rules/luau/parent-require must check");
    assert_snapshot!(
        "luau_parent_require_diagnostics",
        render_diagnostics(&report.diagnostics)
    );
}

#[test]
fn cli_check_emits_github_annotations_and_nonzero_exit_on_errors() {
    let fixture = fixture_dir("rules/rust/core");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = cli::run(
        [
            "kiban".into(),
            "check".into(),
            "--dir".into(),
            fixture.display().to_string(),
            "--profile".into(),
            "ci".into(),
            "--no-cache".into(),
        ],
        &mut out,
        &mut err,
    );

    assert_eq!(
        code,
        ExitCode::FAILURE,
        "kiban check must exit non-zero when error diagnostics exist"
    );
    assert!(err.is_empty(), "stderr must stay empty on normal check run");
    let stdout = String::from_utf8(out).expect("stdout must be UTF-8");
    assert_snapshot!("rust_core_github_annotations", stdout);
}
