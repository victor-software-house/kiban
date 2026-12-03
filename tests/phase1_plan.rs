//! Tests for `.kiban/` loading, `.luaurc` aliases, and Phase 1 planning.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{self, ExitCode};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, fs};

use kiban::cli;
use kiban::error::KibanError;
use kiban::loader::BuiltinPackSource;
use kiban::plan::{PlanFilter, Severity, TargetOs};
use kiban::sandbox::evaluate_plan;

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(tag: &str) -> Self {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = process::id();
        let path = env::temp_dir().join(format!("kiban-test-{tag}-{pid}-{seq}"));
        let _ = fs::remove_dir_all(&path);
        assert!(
            fs::create_dir_all(&path).is_ok(),
            "failed to create scratch directory"
        );
        Self { path }
    }

    fn write(&self, rel: &str, contents: &str) {
        let full = self.path.join(rel);
        if let Some(parent) = full.parent() {
            assert!(
                fs::create_dir_all(parent).is_ok(),
                "failed to create parent directory"
            );
        }
        assert!(
            fs::write(&full, contents).is_ok(),
            "failed to write fixture file"
        );
    }

    fn root(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn loads_split_kiban_directory_with_luaurc_aliases_without_running_callbacks()
-> Result<(), Box<dyn Error>> {
    let dir = ScratchDir::new("split-dir");
    dir.write(
        ".luaurc",
        r#"{ "languageMode": "strict", "aliases": { "lib": "./.kiban/lib" } }"#,
    );
    dir.write(
        ".kiban/lib/shared.luau",
        r#"return { shared_globs = { "src/**/*.rs" }, extra_words = { kiban = "kiban" } }"#,
    );
    dir.write(
        ".kiban/init.luau",
        r#"
repo {
  default_branch = "main",
  generated = { "Cargo.lock", "CHANGELOG.md" },
}
use { "@std/rust-workspace" }
disable { "rust/placeholder-name" }
profile "pre-push" {
  run = { "custom:fast", "typos" },
}
profile "ci" {
  format = "github",
  run = { "all" },
}
"#,
    );
    dir.write(
        ".kiban/tools.luau",
        r#"
local shared = require("@lib/shared")
tool "typos" { bin = "typos", globs = { "**/*" } }
configure "typos" { extend_words = shared.extra_words }
"#,
    );
    dir.write(
        ".kiban/checks/custom.luau",
        r#"
local shared = require("@lib/shared")
check "custom:fast" {
  globs = shared.shared_globs,
  tools = { "shellcheck" },
  run = function()
    error("Phase 1 must never invoke run callbacks")
  end,
  fix = function()
    error("Phase 1 must never invoke fix callbacks")
  end,
}
check "custom:heavy" {
  tools = { "cargo-semver-checks" },
  os = "linux",
  run = function()
    error("Phase 1 must never invoke run callbacks")
  end,
}
"#,
    );
    dir.write(
        ".kiban/rust.luau",
        r#"
rule "rust/custom-rule" {
  lang = "rust",
  on = "string_literal",
  severity = "warn",
  message = "demo rule",
}
"#,
    );

    let plan = evaluate_plan(dir.root(), &BuiltinPackSource)?;

    assert_eq!(
        plan.sources,
        vec![
            ".kiban/init.luau",
            ".kiban/rust.luau",
            ".kiban/tools.luau",
            ".kiban/checks/custom.luau",
        ],
        "sources must load init.luau first, then sorted top-level, then checks, skipping lib/"
    );
    assert_eq!(
        plan.repo.default_branch.as_deref(),
        Some("main"),
        "default_branch must match repo block"
    );
    assert_eq!(plan.packs, vec!["@std/rust-workspace"], "packs must load");
    assert!(
        plan.disabled.contains("rust/placeholder-name"),
        "disabled rule must be recorded"
    );
    assert_eq!(plan.rules.len(), 1, "one custom rule must be captured");
    assert_eq!(
        plan.rules[0].severity,
        Severity::Warn,
        "rule severity must parse"
    );
    assert_eq!(plan.checks.len(), 2, "two checks must be captured");
    assert!(
        plan.checks[0].has_run && plan.checks[0].has_fix,
        "callbacks must be detected without executing"
    );

    let pre_push_tools = plan.required_tools(&PlanFilter {
        profile: Some("pre-push".to_owned()),
        host_os: Some(TargetOs::Linux),
        ..PlanFilter::default()
    })?;
    assert_eq!(
        pre_push_tools,
        vec!["shellcheck", "typos"],
        "pre-push profile must include only active profile tools"
    );
    Ok(())
}

#[test]
fn rejects_parent_directory_require_traversal() {
    let dir = ScratchDir::new("parent-require");
    dir.write(".kiban/lib/secret.luau", "return {}");
    dir.write(
        ".kiban/checks/bad.luau",
        r#"local _ = require("../lib/secret")"#,
    );

    let result = evaluate_plan(dir.root(), &BuiltinPackSource);
    assert!(
        result
            .as_ref()
            .err()
            .is_some_and(|err| err.to_string().contains("parent-directory traversal")),
        "require with '..' must fail naming parent-directory traversal"
    );
}

#[test]
fn rejects_impure_top_level_os_and_enforces_cpu_cap() {
    let dir = ScratchDir::new("impure-phase1");
    dir.write("kiban.luau", "local _ = os.time()\n");
    let os_res = evaluate_plan(dir.root(), &BuiltinPackSource);
    assert!(
        matches!(os_res, Err(KibanError::Luau { .. })),
        "calling os in Phase 1 must fail with Luau error"
    );

    let loop_dir = ScratchDir::new("cpu-cap");
    loop_dir.write("kiban.luau", "while true do end\n");
    let cap_res = evaluate_plan(loop_dir.root(), &BuiltinPackSource);
    assert!(
        cap_res
            .as_ref()
            .err()
            .is_some_and(|err| err.to_string().contains("CPU budget exceeded")),
        "infinite loop in Phase 1 must trip the 10 ms CPU cap"
    );
}

#[test]
fn cli_plan_outputs_json_and_tools() {
    let dir = ScratchDir::new("cli-plan");
    dir.write(
        "kiban.luau",
        r#"
use { "@std/rust" }
tool "typos" { bin = "typos", globs = { "**/*" } }
profile "fast" { run = { "typos" } }
"#,
    );

    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = cli::run(
        [
            "kiban".into(),
            "plan".into(),
            "--dir".into(),
            dir.root().display().to_string(),
            "--profile".into(),
            "fast".into(),
            "--tools".into(),
        ],
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::SUCCESS, "kiban plan --tools must succeed");
    assert!(err.is_empty(), "stderr must be empty on success");
    assert_eq!(
        String::from_utf8(out).as_deref(),
        Ok("typos\n"),
        "kiban plan --tools must print only active tools"
    );
}
