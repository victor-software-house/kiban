//! Tests for tool adapters, language checks, and Rust check commands.

#[cfg(unix)]
use std::io;
use std::path::Path;

use indoc::indoc;
use kiban::{
    core::{
        plan::{Plan, Severity, ToolAdapterSpec},
        trust::TrustLevel,
    },
    engine::{
        adapters::{
            AdapterId, FIXED_ROOT_CONFIGS, default_cfg_cache_dir, format_with_adapters,
            is_fixed_root_config, materialize_adapter_config, resolve_active_adapters,
            run_adapters_on_buffer, run_adapters_on_files,
        },
        checks::Selector,
        files::{DiscoveredFile, FileScope, discover_files},
    },
    syntax::lang::Language,
};
use rstest::rstest;
use serde_json::json;

#[cfg(unix)]
use crate::common::Scenario;
use crate::common::{Suite, kiban_cmd};

#[rstest]
#[case::rust(Language::Rust, "rust", "rs", "a.rs")]
#[case::bash(Language::Bash, "bash", "sh", "run.sh")]
#[case::nix(Language::Nix, "nix", "nix", "flake.nix")]
#[case::toml(Language::Toml, "toml", "toml", "Cargo.toml")]
#[case::yaml(Language::Yaml, "yaml", "yml", "ci.yml")]
#[case::luau(Language::Luau, "luau", "luau", "kiban.luau")]
#[case::swift(Language::Swift, "swift", "swift", "App.swift")]
#[case::go(Language::Go, "go", "golang", "main.go")]
#[case::python(Language::Python, "python", "py", "app.py")]
#[case::ts(Language::TypeScript, "typescript", "ts", "index.mts")]
#[case::tsx(Language::Tsx, "tsx", "tsx", "App.tsx")]
fn language_detection_covers_all_variants(
    #[case] lang: Language,
    #[case] canonical: &str,
    #[case] alias: &str,
    #[case] filename: &str,
) {
    assert_eq!(lang.as_str(), canonical);
    assert_eq!(Language::parse_str(canonical), Some(lang));
    assert_eq!(Language::parse_str(alias), Some(lang));
    assert_eq!(Language::from_path(Path::new(filename)), Some(lang));
    assert_eq!(Language::detect(Path::new(filename), b""), Some(lang));
    assert!(lang.grammar().abi_version() > 0);
}

#[rstest]
#[case::env_bash(
    indoc! {b"
        #!/usr/bin/env -S bash
        echo hi
    "},
    Some(Language::Bash)
)]
#[case::bin_sh(
    indoc! {b"
        #!/bin/sh
        echo hi
    "},
    Some(Language::Bash)
)]
#[case::env_dash(b"#!/usr/bin/env dash\n", Some(Language::Bash))]
#[case::python(
    indoc! {b"
        #!/usr/bin/env python3
        print(1)
    "},
    Some(Language::Python)
)]
#[case::plain(b"plain text", None)]
#[case::invalid_utf8(b"\xff\xfe", None)]
fn language_shebang_and_unknown_inputs(#[case] src: &[u8], #[case] expected: Option<Language>) {
    assert_eq!(Language::from_shebang(src), expected);
    assert_eq!(Language::detect(Path::new("script"), src), expected);
    assert_eq!(Language::parse_str("unknown-lang"), None);
    assert_eq!(Language::from_path(Path::new("README.md")), None);
}

#[rstest]
#[case::tombi("tombi")]
#[case::rustfmt("rustfmt")]
#[case::clippy("clippy")]
#[case::cargo_deny("cargo-deny")]
#[case::oxlint("oxlint")]
#[case::golangci_lint("golangci-lint")]
#[case::swift_format("swift-format")]
fn fixed_root_tools_are_recognized(#[case] tool: &str) {
    assert!(is_fixed_root_config(tool), "expected fixed tool: {tool}");
}

#[test]
fn adapter_registry_and_config_materialization_cover_every_adapter() {
    let suite = Suite::new("adapter-configs").expect("suite");
    let sc = suite.scenario("cache").expect("scenario");
    let cache_dir = sc.path().join("cfg-cache");

    assert!(default_cfg_cache_dir().is_some());
    for fixed in FIXED_ROOT_CONFIGS {
        assert!(is_fixed_root_config(fixed), "expected fixed: {fixed}");
    }
    assert!(!is_fixed_root_config("typos"));
    assert_eq!(AdapterId::parse("unknown/rule"), None);

    let mut plan = Plan::default();
    plan.overrides.extend([
        (
            "hakkiri".to_owned(),
            json!({
                "fail_level": "warning",
                "rules": ["ProseStyle.GradeLevel"],
                "nested": { "flag": true, "limit": 8 },
                "empty_list": [],
                "empty_obj": {},
                "note": "hello: world"
            }),
        ),
        (
            "arbitre".to_owned(),
            json!({ "self-hosted-runner": { "labels": ["ubuntu-26.04"] } }),
        ),
        (
            "shellcheck".to_owned(),
            json!({
                "enable": ["all"],
                "external-sources": true,
                "severity": "warning",
                "max": 5,
                "ignored": null
            }),
        ),
        (
            "shfmt".to_owned(),
            json!({
                "indent": 4,
                "binary_next_line": true,
                "case_indent": true,
                "space_redirects": true,
                "simplify": true,
                "language_dialect": "bash"
            }),
        ),
    ]);

    let empty_globs: &[&str] = &[];
    for &adapter in AdapterId::ALL {
        assert_eq!(AdapterId::parse(adapter.as_str()), Some(adapter));
        assert_ne!(adapter.default_globs(), empty_globs);
        let first = materialize_adapter_config(adapter, &plan, Some(&cache_dir))
            .expect("materialize first")
            .expect("config path present");
        assert!(first.is_file());
        let second = materialize_adapter_config(adapter, &plan, Some(&cache_dir))
            .expect("materialize cached")
            .expect("cached path present");
        assert_eq!(first, second);
    }

    let empty_plan = Plan::default();
    assert_eq!(
        materialize_adapter_config(AdapterId::Hakkiri, &empty_plan, Some(&cache_dir))
            .expect("empty hakkiri"),
        None
    );
    assert_eq!(
        materialize_adapter_config(AdapterId::Shellcheck, &empty_plan, Some(&cache_dir))
            .expect("empty shellcheck"),
        None
    );

    let mut legacy_plan = Plan::default();
    legacy_plan.overrides.insert(
        "jactionlint".to_owned(),
        json!({ "self-hosted-runner": { "labels": ["ubuntu-26.04"] } }),
    );
    let legacy_cfg = materialize_adapter_config(AdapterId::Arbitre, &legacy_plan, Some(&cache_dir))
        .expect("legacy jactionlint config")
        .expect("legacy config path present");
    assert!(legacy_cfg.is_file());
    legacy_plan.disabled.insert("jactionlint".to_owned());
    assert!(
        resolve_active_adapters(&legacy_plan, &[], TrustLevel::Trusted, Some(&cache_dir))
            .expect("resolve disabled legacy")
            .is_empty()
    );
}

#[cfg(unix)]
fn build_stub_adapter_plan(sc: &Scenario) -> io::Result<Plan> {
    let stubs: [(&str, &str, &str, &str); 8] = [
        (
            "typos",
            "bin/typos",
            "**/*.md",
            indoc! {r#"
                #!/bin/sh
                printf '%s\n' '{"type":"typo","line_num":1,"byte_offset":4,"typo":"blorp","corrections":["the"]}'
                printf '%s\n' '{"type":"typo","line_num":1,"byte_offset":10,"typo":"florb","corrections":[]}'
                printf '%s\n' '{"type":"binary_file"}'
                printf '%s\n' 'not-json'
                exit 2
            "#},
        ),
        (
            "rumdl",
            "bin/rumdl",
            "**/*.md",
            indoc! {r##"
                #!/bin/sh
                for arg in "$@"; do
                  if [ "$arg" = "fmt" ]; then
                    sed 's/blorp/the/g'
                    exit 0
                  fi
                done
                printf '%s\n' '[{"line":1,"column":1,"rule":"MD041","message":"missing heading","severity":"warning","fix":{"range":{"start":0,"end":3},"replacement":"# A"}}]'
                exit 1
            "##},
        ),
        (
            "hakkiri",
            "bin/hakkiri",
            "**/*.md",
            indoc! {r#"
                #!/bin/sh
                printf '%s\n' '{"alerts":[{"line":1,"column":1,"end_line":1,"end_column":4,"level":"error","rule":"ProseStyle.Word","message":"replace word"}]}'
                exit 1
            "#},
        ),
        (
            "shellcheck",
            "bin/shellcheck",
            "**/*.sh",
            indoc! {r#"
                #!/bin/sh
                printf '%s\n' '[{"line":2,"endLine":2,"column":6,"endColumn":8,"level":"error","code":2086,"message":"quote variable"}]'
                exit 1
            "#},
        ),
        (
            "shfmt",
            "bin/shfmt",
            "**/*.sh",
            indoc! {r#"
                #!/bin/sh
                sed 's/echo \$x/echo "$x"/g'
            "#},
        ),
        (
            "arbitre",
            "bin/arbitre",
            ".github/workflows/*.yml",
            indoc! {r#"
                #!/bin/sh
                printf '%s\n' '[{"line":1,"column":1,"end_line":1,"end_column":5,"id":"runner-label","severity":"warn","message":"unknown label","fix":{"edits":[{"start":0,"end":4,"new_text":"name"}]}}]'
                exit 1
            "#},
        ),
        (
            "stylua",
            "bin/stylua",
            "**/*.luau",
            indoc! {r"
                #!/bin/sh
                sed 's/local x=1/local x = 1/g'
            "},
        ),
        (
            "nixfmt",
            "bin/nixfmt",
            "**/*.nix",
            indoc! {r"
                #!/bin/sh
                sed 's/{a=1;}/{ a = 1; }/g'
            "},
        ),
    ];

    let mut plan = Plan::default();
    plan.overrides
        .insert("hakkiri".to_owned(), json!({ "fail_level": "warning" }));
    plan.overrides
        .insert("shellcheck".to_owned(), json!({ "severity": "warning" }));
    for (id, rel, glob, script) in stubs {
        let bin = sc.executable(rel, script)?;
        plan.tools.push(ToolAdapterSpec {
            id: id.to_owned(),
            bin: bin.display().to_string(),
            globs: vec![glob.to_owned()],
            defined_in: "kiban.luau".to_owned(),
        });
    }
    Ok(plan)
}

#[cfg(unix)]
#[rstest]
#[case::markdown(
    "README.md",
    "say blorp florb\n",
    &[
        ("typos/spelling", Severity::Error, true),
        ("typos/spelling", Severity::Error, false),
        ("rumdl/MD041", Severity::Warn, true),
        ("hakkiri/ProseStyle.Word", Severity::Error, false),
    ]
)]
#[case::shell(
    "scripts/run.sh",
    indoc! {"
        #!/bin/sh
        echo $x
    "},
    &[
        ("shellcheck/SC2086", Severity::Error, false),
        ("shfmt/format", Severity::Error, true),
    ]
)]
#[case::workflow(
    ".github/workflows/ci.yml",
    "name: ci\n",
    &[("arbitre/runner-label", Severity::Warn, true)]
)]
#[case::luau(
    "kiban.luau",
    "local x=1\n",
    &[("stylua/format", Severity::Error, true)]
)]
#[case::nix(
    "flake.nix",
    "{a=1;}\n",
    &[("nixfmt/format", Severity::Error, true)]
)]
fn stub_linter_adapters_parse_structured_outputs(
    #[case] rel_path: &str,
    #[case] source: &str,
    #[case] expected: &[(&str, Severity, bool)],
) {
    let suite = Suite::new("adapter-linter-stubs").expect("suite");
    let sc = suite.scenario("repo").expect("scenario");
    let cache_dir = sc.path().join("cfg");
    let plan = build_stub_adapter_plan(&sc).expect("build stub plan");

    let resolved = resolve_active_adapters(&plan, &[], TrustLevel::Trusted, Some(&cache_dir))
        .expect("resolve adapters");
    assert_eq!(resolved.len(), 8);

    let diags = run_adapters_on_buffer(
        sc.path(),
        &plan,
        rel_path,
        source,
        &[],
        TrustLevel::Trusted,
        Some(&cache_dir),
    )
    .expect("run adapters on buffer");

    let actual: Vec<(&str, Severity, bool)> = diags
        .iter()
        .map(|d| (d.rule_id.as_str(), d.severity, d.fix.is_some()))
        .collect();
    assert_eq!(actual, expected);
}

#[cfg(unix)]
#[rstest]
#[case::canonical("arbitre", &["arbitre/runner-label"])]
#[case::legacy_alias("jactionlint", &["arbitre/runner-label"])]
#[case::exact_rule("arbitre/runner-label", &["arbitre/runner-label"])]
#[case::legacy_exact_rule("jactionlint/runner-label", &["arbitre/runner-label"])]
#[case::unmatched_rule("arbitre/other-rule", &[])]
fn stub_linter_adapter_selectors_match_canonical_and_legacy_keys(
    #[case] raw_selector: &str,
    #[case] expected: &[&str],
) {
    let suite = Suite::new("adapter-selectors").expect("suite");
    let sc = suite.scenario("repo").expect("scenario");
    let cache_dir = sc.path().join("cfg");
    let plan = build_stub_adapter_plan(&sc).expect("build stub plan");
    let selector = Selector::parse(raw_selector);

    let diags = run_adapters_on_buffer(
        sc.path(),
        &plan,
        ".github/workflows/ci.yml",
        "name: ci\n",
        &[selector],
        TrustLevel::Trusted,
        Some(&cache_dir),
    )
    .expect("run adapters with selector");

    let actual: Vec<&str> = diags.iter().map(|d| d.rule_id.as_str()).collect();
    assert_eq!(actual, expected);

    let mut disabled_plan = plan;
    disabled_plan
        .disabled
        .insert("jactionlint/runner-label".to_owned());
    let suppressed = run_adapters_on_buffer(
        sc.path(),
        &disabled_plan,
        ".github/workflows/ci.yml",
        "name: ci\n",
        &[],
        TrustLevel::Trusted,
        Some(&cache_dir),
    )
    .expect("run adapters with legacy rule disabled");
    assert_eq!(
        suppressed,
        Vec::new(),
        "legacy rule disable must suppress diagnostics"
    );
}

#[cfg(unix)]
#[test]
fn stub_linter_adapters_run_on_discovered_files() {
    let suite = Suite::new("adapter-file-stubs").expect("suite");
    let sc = suite.scenario("repo").expect("scenario");
    let cache_dir = sc.path().join("cfg");
    let plan = build_stub_adapter_plan(&sc).expect("build stub plan");

    sc.file("README.md", "say blorp florb\n").expect("write md");
    let discovered: Vec<DiscoveredFile> =
        discover_files(sc.path(), &[], &FileScope::All).expect("discover");
    let file_diags = run_adapters_on_files(
        sc.path(),
        &plan,
        &discovered,
        &[],
        TrustLevel::Trusted,
        Some(&cache_dir),
    )
    .expect("run adapters on files");
    let md_rules: Vec<&str> = file_diags
        .iter()
        .filter(|d| d.path == "README.md")
        .map(|d| d.rule_id.as_str())
        .collect();
    assert_eq!(
        md_rules,
        vec![
            "typos/spelling",
            "typos/spelling",
            "rumdl/MD041",
            "hakkiri/ProseStyle.Word"
        ]
    );
}

#[cfg(unix)]
#[rstest]
#[case::markdown("README.md", "blorp\n", "the\n")]
#[case::shell(
    "scripts/run.sh",
    indoc! {"
        #!/bin/sh
        echo $x
    "},
    indoc! {r#"
        #!/bin/sh
        echo "$x"
    "#}
)]
#[case::luau("kiban.luau", "local x=1\n", "local x = 1\n")]
#[case::nix("flake.nix", "{a=1;}\n", "{ a = 1; }\n")]
fn stub_formatter_adapters_reformat_sources(
    #[case] rel_path: &str,
    #[case] source: &str,
    #[case] expected: &str,
) {
    let suite = Suite::new("adapter-fmt-stubs").expect("suite");
    let sc = suite.scenario("repo").expect("scenario");
    let cache_dir = sc.path().join("cfg");
    let plan = build_stub_adapter_plan(&sc).expect("build stub plan");

    let formatted = format_with_adapters(
        sc.path(),
        &plan,
        rel_path,
        source,
        TrustLevel::Trusted,
        Some(&cache_dir),
    )
    .expect("format buffer");
    assert_eq!(formatted.as_deref(), Some(expected));
}

#[cfg(unix)]
#[derive(Clone, Copy)]
enum VerConfig {
    Absent,
    Present,
}

#[cfg(unix)]
#[derive(Clone, Copy)]
enum SubprocOutcome {
    Pass,
    Fail,
}

#[cfg(unix)]
#[rstest]
#[case::features_pass(&["rust/features"], &[], VerConfig::Absent, SubprocOutcome::Pass)]
#[case::features_fail(
    &["rust/features"],
    &[("STUB_CARGO_FAIL", "1")],
    VerConfig::Absent,
    SubprocOutcome::Fail
)]
#[case::versions_absent_config(&["rust/versions"], &[], VerConfig::Absent, SubprocOutcome::Pass)]
#[case::versions_missing_env(
    &["rust/versions"],
    &[("VERCTL_CONFIG", "missing.yaml")],
    VerConfig::Absent,
    SubprocOutcome::Fail
)]
#[case::semver_missing_config(&["rust/semver"], &[], VerConfig::Absent, SubprocOutcome::Fail)]
#[case::versions_and_semver_pass(
    &["rust/versions", "rust/semver"],
    &[],
    VerConfig::Present,
    SubprocOutcome::Pass
)]
#[case::versions_and_semver_fail(
    &["rust/versions", "rust/semver"],
    &[("STUB_VERCTL_FAIL", "1")],
    VerConfig::Present,
    SubprocOutcome::Fail
)]
fn rust_subprocess_checks_handle_pass_fail_and_missing_configs(
    #[case] selectors: &[&str],
    #[case] extra_env: &[(&str, &str)],
    #[case] ver_config: VerConfig,
    #[case] expected: SubprocOutcome,
) {
    let suite = Suite::new("rust-subproc-checks").expect("suite");
    let sc = suite.scenario("crate").expect("scenario");

    sc.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.1.0"
            edition = "2024"
        "#},
    )
    .expect("write Cargo.toml");
    sc.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            configure "rust/features" {
              sets = { "json", { "yaml", "toml" } },
            }
        "#},
    )
    .expect("write kiban.luau");
    if matches!(ver_config, VerConfig::Present) {
        sc.file(".ctl/ver.yaml", "packages: []\n")
            .expect("write .ctl/ver.yaml");
    }

    #[expect(
        clippy::literal_string_with_formatting_args,
        reason = "shell parameter expansion uses braces"
    )]
    let stub_cargo = sc
        .executable(
            "stub-bin/cargo",
            indoc! {r#"
                #!/bin/sh
                if [ "${STUB_CARGO_FAIL:-0}" = "1" ]; then
                  echo "error[E0433]: failed to resolve feature" >&2
                  exit 1
                fi
                exit 0
            "#},
        )
        .expect("stub cargo");
    #[expect(
        clippy::literal_string_with_formatting_args,
        reason = "shell parameter expansion uses braces"
    )]
    let _ = sc
        .executable(
            "stub-bin/verctl",
            indoc! {r#"
                #!/bin/sh
                if [ "${STUB_VERCTL_FAIL:-0}" = "1" ]; then
                  echo "version mismatch detected" >&2
                  exit 1
                fi
                exit 0
            "#},
        )
        .expect("stub verctl");

    let bin_dir = stub_cargo.parent().expect("stub-bin parent");
    let path_env = format!("{}:/usr/bin:/bin", bin_dir.display());
    let dir_str = sc.path().display().to_string();

    let mut cmd = kiban_cmd();
    cmd.env("PATH", &path_env)
        .env_remove("VERCTL_CONFIG")
        .args(["check", "--dir", &dir_str, "--no-cache", "--format", "json"])
        .args(selectors)
        .envs(extra_env.iter().copied());

    let output = cmd.output().expect("spawn kiban");
    let expect_ok = matches!(expected, SubprocOutcome::Pass);
    assert_eq!(
        output.status.success(),
        expect_ok,
        "unexpected status for {selectors:?}: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
}
