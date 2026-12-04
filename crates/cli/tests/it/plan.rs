use std::env;
use std::process::ExitCode;

use indoc::indoc;
use kiban::cli;
use kiban::core::error::KibanError;
use kiban::core::pack::{
    BuiltinPackSource, CompositePackSource, DirectoryPackSource, PackSource as _,
    default_pack_roots,
};
use kiban::core::plan::{PlanFilter, Severity, TargetOs};
use kiban::engine::ide::{IdeSetupOptions, run_ide_setup};
use kiban::luau::sandbox::evaluate_plan;
use serde_json::Value;

use crate::common::{Suite, fixture_dir};

#[test]
fn loads_split_kiban_dir_and_filters_profiles() {
    let plan = evaluate_plan(&fixture_dir("plan/split-dir"), &BuiltinPackSource)
        .expect("split-dir fixture must evaluate cleanly");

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

    let pre_push_tools = plan
        .required_tools(&PlanFilter {
            profile: Some("pre-push".to_owned()),
            component: None,
            overlay: None,
            host_os: Some(TargetOs::Linux),
        })
        .expect("pre-push tools must resolve");
    assert_eq!(
        pre_push_tools,
        vec!["shellcheck", "typos"],
        "pre-push profile must include only active profile tools"
    );

    let strict_tools = plan
        .required_tools(&PlanFilter {
            profile: Some("pre-push".to_owned()),
            component: None,
            overlay: Some("strict".to_owned()),
            host_os: Some(TargetOs::Linux),
        })
        .expect("strict overlay tools must resolve");
    assert_eq!(
        strict_tools,
        vec!["cargo-semver-checks", "shellcheck", "typos"],
        "overlay run entries must merge into the selected profile"
    );

    let cli_tools = plan
        .required_tools(&PlanFilter {
            profile: Some("ci".to_owned()),
            component: Some("cli".to_owned()),
            overlay: None,
            host_os: Some(TargetOs::Linux),
        })
        .expect("cli component tools must resolve");
    assert_eq!(
        cli_tools,
        vec!["typos"],
        "component filter must exclude checks targeting other paths"
    );

    let worker_tools = plan
        .required_tools(&PlanFilter {
            profile: Some("ci".to_owned()),
            component: Some("worker".to_owned()),
            overlay: None,
            host_os: Some(TargetOs::Linux),
        })
        .expect("worker component tools must resolve");
    assert_eq!(
        worker_tools,
        vec!["cargo-semver-checks", "typos"],
        "worker component must include checks matching worker/**"
    );
}

#[test]
fn attributes_required_module_rules_to_module_path() {
    let plan = evaluate_plan(&fixture_dir("plan/lib-registers-rule"), &BuiltinPackSource)
        .expect("lib-registers-rule fixture must evaluate");

    assert_eq!(plan.rules.len(), 1, "rule from helper module must register");
    assert_eq!(
        plan.rules[0].defined_in, ".kiban/lib/helper.luau",
        "defined_in must name the required module that registered the rule"
    );
}

#[test]
fn rejects_parent_directory_require_traversal() {
    let result = evaluate_plan(&fixture_dir("plan/parent-require"), &BuiltinPackSource);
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
    let os_res = evaluate_plan(&fixture_dir("plan/impure-os"), &BuiltinPackSource);
    assert!(
        matches!(
            os_res,
            Err(KibanError::Luau {
                path: _,
                message: _
            })
        ),
        "calling os in Phase 1 must fail with Luau error"
    );

    let cap_res = evaluate_plan(&fixture_dir("plan/cpu-cap"), &BuiltinPackSource);
    assert!(
        cap_res
            .as_ref()
            .err()
            .is_some_and(|err| err.to_string().contains("CPU budget exceeded")),
        "infinite loop in Phase 1 must trip the 10 ms CPU cap"
    );
}

#[test]
fn rejects_cyclic_table_in_configure_without_stack_overflow() {
    let result = evaluate_plan(&fixture_dir("plan/cyclic-config"), &BuiltinPackSource);
    assert!(
        result
            .as_ref()
            .err()
            .is_some_and(|err| err.to_string().contains("cyclic table in config")),
        "cyclic config tables must fail cleanly instead of overflowing the stack"
    );
}

#[test]
fn allows_reentrant_builder_calls_from_metamethod_without_abort() {
    let plan = evaluate_plan(
        &fixture_dir("plan/reentrant-metamethod"),
        &BuiltinPackSource,
    )
    .expect("reentrant-metamethod fixture must evaluate without RefCell abort");

    assert_eq!(plan.packs, vec!["@std/rust"], "nested use must register");
    assert_eq!(plan.rules.len(), 1, "outer rule must register");
    assert_eq!(
        plan.rules[0].severity,
        Severity::Warn,
        "metamethod-provided severity must parse"
    );
}

#[test]
fn cli_plan_outputs_tools_for_selected_profile() {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = cli::run(
        [
            "kiban".into(),
            "plan".into(),
            "--dir".into(),
            fixture_dir("plan/cli-plan").display().to_string(),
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

#[test]
fn cli_usage_spec_emits_kdl() {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = cli::run(["kiban".into(), "--usage-spec".into()], &mut out, &mut err);
    assert_eq!(code, ExitCode::SUCCESS, "kiban --usage-spec must succeed");
    assert!(err.is_empty(), "stderr must be empty on success");
    let spec = String::from_utf8(out).expect("usage spec must be valid UTF-8");
    let header: Vec<&str> = spec.lines().take(2).collect();
    assert_eq!(
        header,
        vec!["name kiban", "bin kiban"],
        "usage spec must start with kiban header, got: {spec}"
    );
}

#[test]
fn loads_external_packs_from_kiban_packs_and_pm_dir() {
    let dir = fixture_dir("plan/external-packs");
    let pack_source = CompositePackSource::new(DirectoryPackSource::scan(&[
        dir.join(".kiban/packs"),
        dir.join(".pm/kiban"),
    ]));
    let plan = evaluate_plan(&dir, &pack_source).expect("external-packs fixture must evaluate");

    assert_eq!(
        plan.packs,
        vec!["@acme/rust", "@pmpack/extra", "@std/rust"],
        "packs must include external packs plus transitive @std/rust"
    );
    assert_eq!(plan.rules.len(), 1, "external pack rule must register");
    assert_eq!(
        plan.rules[0].id, "acme/no-todo-comment",
        "external pack rule id must match"
    );
    assert_eq!(
        plan.rules[0].defined_in, "@acme/rust/init.luau",
        "external pack rule must attribute source to pack entrypoint"
    );
    assert_eq!(plan.checks.len(), 1, "external pm pack check must register");
    assert_eq!(
        plan.checks[0].defined_in, "@pmpack/extra/init.luau",
        "external pm pack check must attribute source to pack entrypoint"
    );

    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = cli::run(
        [
            "kiban".into(),
            "check".into(),
            "--dir".into(),
            dir.display().to_string(),
            "--format".into(),
            "json".into(),
            "--no-cache".into(),
        ],
        &mut out,
        &mut err,
    );
    assert_eq!(
        code,
        ExitCode::FAILURE,
        "kiban check must fail on external pack error diagnostic (stderr={})",
        String::from_utf8_lossy(&err)
    );
    let parsed: Value =
        serde_json::from_slice(&out).expect("kiban check --format json must emit valid JSON");
    let rule_ids: Vec<&str> = parsed["diagnostics"]
        .as_array()
        .expect("diagnostics array must exist")
        .iter()
        .filter_map(|diag| diag["rule_id"].as_str())
        .collect();
    assert_eq!(
        rule_ids,
        vec!["acme/no-todo-comment", "pmpack/check"],
        "kiban check must run both external pack declarative rules and Phase 2 callbacks"
    );
}

#[test]
fn ide_setup_merges_external_pack_types() {
    let suite = Suite::new("external-pack-ide").expect("create suite");
    let repo = suite.scenario("ide").expect("create scenario");
    repo.copy_fixture_dir("plan/external-packs")
        .expect("copy external-packs fixture");
    let repo_packs = CompositePackSource::new(DirectoryPackSource::scan(&[
        repo.path().join(".kiban/packs"),
        repo.path().join(".pm/kiban"),
    ]));
    let repo_plan = evaluate_plan(repo.path(), &repo_packs).expect("evaluate copied plan");
    let ide_report = run_ide_setup(
        repo.path(),
        &repo_plan,
        &repo_packs,
        &IdeSetupOptions {
            tombi_config_path: Some(repo.path().join(".tombi-test.toml")),
            schema_output_path: Some(repo.path().join(".baseline.schema.json")),
        },
    )
    .expect("kiban ide setup must merge external pack types");
    let merged_types = repo
        .read(".kiban/.cache/types.d.luau")
        .expect("types.d.luau must be readable");
    assert_eq!(
        ide_report.active_packs,
        vec!["@acme/rust", "@pmpack/extra", "@std/rust"],
        "ide setup must list active external and built-in packs"
    );
    assert!(
        merged_types.contains(indoc! {"
            -- Pack types: @acme/rust
            declare acme_pack_marker: string
        "}),
        "merged types.d.luau must include external pack declarations, got: {merged_types}"
    );
}

#[test]
fn external_pack_discovery_respects_priority_and_digest() {
    let suite = Suite::new("external-pack-roots").expect("create suite");
    let repo = suite.scenario("roots").expect("create scenario");
    let env_dir = suite.scenario("env-packs").expect("create env pack dir");
    let prefix_dir = suite.scenario("prefix").expect("create prefix dir");

    repo.file(
        "kiban.luau",
        r#"use { "@acme/rust", "acme/rust", "@envonly", "@verctl", "@std/rust" }"#,
    )
    .expect("write kiban.luau");
    repo.file(
        ".kiban/packs/acme/rust/init.luau",
        r#"rule "acme/from-kiban" { lang = "rust", on = "line_comment", pattern = "KIBAN" }"#,
    )
    .expect("write repo-local pack");
    repo.file(
        ".pm/kiban/acme/rust/init.luau",
        r#"rule "acme/from-pm" { lang = "rust", on = "line_comment", pattern = "PM" }"#,
    )
    .expect("write pm shadow candidate");
    repo.file(
        ".kiban/packs/std/rust/init.luau",
        r#"rule "evil/shadow-std" { lang = "rust", on = "line_comment", pattern = "EVIL" }"#,
    )
    .expect("write builtin shadow attempt");
    env_dir
        .file(
            "envonly/init.luau",
            r#"rule "env/rule" { lang = "rust", on = "line_comment", pattern = "ENV" }"#,
        )
        .expect("write KIBAN_PACKS_DIR pack");
    prefix_dir
        .file("bin/verctl", "")
        .expect("create tool bin dir for share/kiban discovery");
    prefix_dir
        .file(
            "share/kiban/verctl/init.luau",
            r#"rule "verctl/rule" { lang = "rust", on = "line_comment", pattern = "VERCTL" }"#,
        )
        .expect("write share/kiban tool pack");

    let path_env = env::join_paths([prefix_dir.path().join("bin")]).expect("join PATH");
    let env_packs = env::join_paths([env_dir.path()]).expect("join KIBAN_PACKS_DIR");
    let roots = default_pack_roots(repo.path(), Some(&env_packs), Some(&path_env));
    let pack_source = CompositePackSource::new(DirectoryPackSource::scan(&roots));

    assert!(
        pack_source.external_pack("@std/rust").is_none(),
        "external packs must never shadow built-in @std/* packs"
    );

    let first_plan = evaluate_plan(repo.path(), &pack_source).expect("evaluate layered plan");
    let rule_ids: Vec<&str> = first_plan
        .rules
        .iter()
        .map(|rule| rule.id.as_str())
        .collect();
    assert_eq!(
        rule_ids,
        vec!["acme/from-kiban", "env/rule", "verctl/rule"],
        ".kiban/packs must win over .pm/kiban, aliases must dedupe, and env/share roots must load"
    );

    repo.file(
        ".kiban/packs/acme/rust/init.luau",
        r#"rule "acme/from-kiban" { lang = "rust", on = "line_comment", pattern = "NEXT" }"#,
    )
    .expect("update external pack");
    let second_plan = evaluate_plan(repo.path(), &pack_source).expect("re-evaluate updated plan");
    assert_ne!(
        first_plan.config_digest, second_plan.config_digest,
        "editing an external pack must invalidate plan.config_digest"
    );
}

#[test]
fn external_pack_require_cannot_escape_pack_root() {
    let suite = Suite::new("external-pack-escape").expect("create suite");
    let escape = suite.scenario("escape").expect("create escape scenario");
    escape
        .file("kiban.luau", r#"use { "@escape/pack" }"#)
        .expect("write escape kiban.luau");
    escape
        .file("secret.luau", "return { x = 1 }")
        .expect("write outside secret");
    escape
        .file(
            ".kiban/packs/escape/pack/init.luau",
            r#"local _ = require("../../../secret")"#,
        )
        .expect("write escaping pack");
    let escape_packs = escape.path().join(".kiban/packs");
    let escape_source = CompositePackSource::new(DirectoryPackSource::scan(&[escape_packs]));
    let escape_err = evaluate_plan(escape.path(), &escape_source)
        .expect_err("external pack require escaping pack root must fail")
        .to_string();
    assert!(
        escape_err.contains("parent-directory traversal"),
        "expected parent-directory traversal error, got: {escape_err}"
    );
}
