use std::path::{Path, PathBuf};
use std::process::ExitCode;

use kiban::cli;
use kiban::core::error::KibanError;
use kiban::core::pack::BuiltinPackSource;
use kiban::core::plan::{PlanFilter, Severity, TargetOs};
use kiban::luau::sandbox::evaluate_plan;

fn fixture_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

#[test]
fn loads_split_kiban_dir_and_filters_profiles() {
    let plan = evaluate_plan(&fixture_dir("split-dir"), &BuiltinPackSource)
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
    let plan = evaluate_plan(&fixture_dir("lib-registers-rule"), &BuiltinPackSource)
        .expect("lib-registers-rule fixture must evaluate");

    assert_eq!(plan.rules.len(), 1, "rule from helper module must register");
    assert_eq!(
        plan.rules[0].defined_in, ".kiban/lib/helper.luau",
        "defined_in must name the required module that registered the rule"
    );
}

#[test]
fn rejects_parent_directory_require_traversal() {
    let result = evaluate_plan(&fixture_dir("parent-require"), &BuiltinPackSource);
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
    let os_res = evaluate_plan(&fixture_dir("impure-os"), &BuiltinPackSource);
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

    let cap_res = evaluate_plan(&fixture_dir("cpu-cap"), &BuiltinPackSource);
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
    let result = evaluate_plan(&fixture_dir("cyclic-config"), &BuiltinPackSource);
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
    let plan = evaluate_plan(&fixture_dir("reentrant-metamethod"), &BuiltinPackSource)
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
            fixture_dir("cli-plan").display().to_string(),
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
