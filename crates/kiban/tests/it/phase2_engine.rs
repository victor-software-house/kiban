//! Tests for static grammars, native rules, cache, and `kiban check`.

use std::path::{Path, PathBuf};
use std::process::{self, ExitCode};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, fs};

use kiban::cli;
use kiban::core::cache::CacheMode;
use kiban::core::pack::BuiltinPackSource;
use kiban::core::plan::Severity;
use kiban::engine::engine::{CheckOptions, run_check};
use kiban::engine::files::FileScope;
use kiban::luau::sandbox::evaluate_plan;
use kiban::syntax::Parser;
use kiban::syntax::ignore::{NO_BARE_IGNORE_RULE, UNUSED_SUPPRESSION_RULE};
use kiban::syntax::lang::Language;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct MaterializedFixture {
    root: PathBuf,
    cache_dir: PathBuf,
}

impl MaterializedFixture {
    fn from_dir(name: &str) -> Self {
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join(name);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let base = env::temp_dir().join(format!("kiban-fixture-{name}-{}-{seq}", process::id()));
        let root = base.join("repo");
        let cache_dir = base.join("cache");
        let _ = fs::remove_dir_all(&base);
        copy_tree_stripping_fixture_ext(&src, &root);
        fs::create_dir_all(&cache_dir).expect("must create temp cache dir");
        Self { root, cache_dir }
    }

    fn path(&self) -> &Path {
        &self.root
    }

    fn cache_file(&self) -> PathBuf {
        self.cache_dir.join("eval.json")
    }
}

impl Drop for MaterializedFixture {
    fn drop(&mut self) {
        if let Some(parent) = self.root.parent() {
            let _ = fs::remove_dir_all(parent);
        }
    }
}

fn copy_tree_stripping_fixture_ext(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("must create materialized fixture dir");
    for entry in fs::read_dir(src).expect("must read fixture dir") {
        let entry = entry.expect("must read fixture entry");
        let path = entry.path();
        let file_name = entry.file_name();
        let raw_name = file_name.to_string_lossy();
        let target_name = raw_name.strip_suffix(".fixture").unwrap_or(&raw_name);
        let target_path = dst.join(target_name);
        if path.is_dir() {
            copy_tree_stripping_fixture_ext(&path, &target_path);
        } else {
            fs::copy(&path, &target_path).expect("must copy fixture file");
        }
    }
}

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
    let fixture = MaterializedFixture::from_dir("eval-rust");
    let plan = evaluate_plan(fixture.path(), &BuiltinPackSource)
        .expect("eval-rust fixture plan must evaluate");
    let report = run_check(
        fixture.path(),
        &plan,
        &CheckOptions {
            scope: FileScope::All,
            cache_mode: CacheMode::Disabled,
            cache_file: None,
        },
    )
    .expect("eval-rust check must succeed");

    let ids: Vec<&str> = report
        .diagnostics
        .iter()
        .map(|d| d.rule_id.as_str())
        .collect();
    assert!(
        report
            .diagnostics
            .iter()
            .all(|d| d.path == "src/violations.rs"),
        "generated files and tests/ allowed names must produce zero findings: {:?}",
        report.diagnostics
    );

    let quote_diag = report
        .diagnostics
        .iter()
        .find(|d| d.rule_id == "rust/no-escaped-quote")
        .expect("must report rust/no-escaped-quote");
    assert_eq!(
        quote_diag.fix.as_ref().map(|f| f.replacement.as_str()),
        Some(r##"r#"{"k":1}"#"##),
        "escaped quote quick-fix must produce minimal raw string"
    );

    assert!(
        ids.contains(&"rust/no-escaped-newline"),
        "must report rust/no-escaped-newline: {ids:?}"
    );
    assert_eq!(
        ids.iter()
            .filter(|&&id| id == "rust/no-bare-multiline-string")
            .count(),
        2,
        "must flag bare multiline and flush-left indoc!, not indented indoc!: {ids:?}"
    );
    assert_eq!(
        ids.iter()
            .filter(|&&id| id == "rust/placeholder-name")
            .count(),
        1,
        "must flag WarningKind and suppress SuppressedInfo: {ids:?}"
    );
    assert!(
        ids.contains(&"rust/concat-macro"),
        "must report rust/concat-macro: {ids:?}"
    );
    assert!(
        ids.contains(&UNUSED_SUPPRESSION_RULE),
        "must report unused kiban-ignore: {ids:?}"
    );
    assert!(
        ids.contains(&NO_BARE_IGNORE_RULE),
        "must report bare kiban-ignore: {ids:?}"
    );

    let custom_diag = report
        .diagnostics
        .iter()
        .find(|d| d.rule_id == "rust/no-dbg-text")
        .expect("must run custom declarative rule without Luau");
    assert_eq!(
        custom_diag.severity,
        Severity::Warn,
        "custom rule severity must match plan"
    );
}

#[test]
fn incremental_blake3_cache_hits_and_invalidates_on_config_change() {
    let fixture = MaterializedFixture::from_dir("eval-rust");
    let mut plan = evaluate_plan(fixture.path(), &BuiltinPackSource)
        .expect("eval-rust fixture plan must evaluate");

    let opts = CheckOptions {
        scope: FileScope::All,
        cache_mode: CacheMode::Enabled,
        cache_file: Some(fixture.cache_file()),
    };

    let first = run_check(fixture.path(), &plan, &opts).expect("first run must succeed");
    assert_eq!(first.cache_hits, 0, "cold run must have zero cache hits");

    let second = run_check(fixture.path(), &plan, &opts).expect("second run must succeed");
    assert_eq!(
        second.cache_hits, first.files_scanned,
        "warm run must serve every file from incremental BLAKE3 cache"
    );
    assert_eq!(
        second.diagnostics, first.diagnostics,
        "cached diagnostics must match fresh run exactly"
    );

    plan.config_digest = "changed-config-digest".to_owned();
    let invalidated =
        run_check(fixture.path(), &plan, &opts).expect("invalidated run must succeed");
    assert_eq!(
        invalidated.cache_hits, 0,
        "changing config_digest must invalidate every cached entry"
    );
}

#[test]
fn detects_parent_require_in_luau_via_treesitter() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("eval-luau");
    let plan = evaluate_plan(&fixture, &BuiltinPackSource).expect("eval-luau plan must evaluate");
    let report = run_check(
        &fixture,
        &plan,
        &CheckOptions {
            scope: FileScope::All,
            cache_mode: CacheMode::Disabled,
            cache_file: None,
        },
    )
    .expect("eval-luau check must succeed");

    assert_eq!(
        report.diagnostics.len(),
        1,
        "must report exactly one luau/no-parent-require error"
    );
    assert_eq!(
        report.diagnostics[0].rule_id, "luau/no-parent-require",
        "luau AST rule must flag require('../secret')"
    );
    assert_eq!(
        report.diagnostics[0].path, "scripts/bad_import.luau",
        "finding must name the offending Luau file"
    );
}

#[test]
fn cli_check_emits_github_annotations_and_nonzero_exit_on_errors() {
    let fixture = MaterializedFixture::from_dir("eval-rust");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = cli::run(
        [
            "kiban".into(),
            "check".into(),
            "--dir".into(),
            fixture.path().display().to_string(),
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
    assert!(
        stdout.contains("::error file=src/violations.rs,"),
        "ci profile must emit GitHub error annotations: {stdout}"
    );
    assert!(
        stdout.contains("::warning file=src/violations.rs,")
            && stdout.contains("title=rust/no-dbg-text::avoid dbg! in source"),
        "ci profile must emit GitHub warning annotations for warn rules: {stdout}"
    );
}
