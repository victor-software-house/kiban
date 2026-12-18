use std::env;
use std::process::ExitCode;

use indoc::indoc;
use kiban::core::error::KibanError;
use kiban::core::pack::{
    BuiltinPackSource, CompositePackSource, DirectoryPackSource, PackSource as _, PmEnv,
    default_pack_roots, pack_roots_for_repo, pm_state_kiban_root,
};
use kiban::core::plan::{PlanFilter, Severity, TargetOs};
use kiban::engine::ide::{IdeSetupOptions, run_ide_setup};
use kiban::luau::loader::discover_config_sources;
use kiban::luau::sandbox::evaluate_plan;
use rstest::rstest;
use serde_json::Value;

use crate::common::{Suite, fixture_dir, run_kiban_bin};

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
    let dir = fixture_dir("plan/cli-plan").display().to_string();
    let (code, stdout, stderr) =
        run_kiban_bin(&["plan", "--dir", &dir, "--profile", "fast", "--tools"]);
    assert_eq!(code, ExitCode::SUCCESS, "kiban plan --tools must succeed");
    assert!(stderr.is_empty(), "stderr must be empty on success");
    assert_eq!(
        stdout, "typos\n",
        "kiban plan --tools must print only active tools"
    );
}

#[test]
fn cli_usage_spec_emits_kdl() {
    let (code, spec, stderr) = run_kiban_bin(&["--usage-spec"]);
    assert_eq!(code, ExitCode::SUCCESS, "kiban --usage-spec must succeed");
    assert!(stderr.is_empty(), "stderr must be empty on success");
    insta::with_settings!({
        filters => vec![(r#"version "[^"]+""#, r#"version "[VERSION]""#)],
    }, {
        insta::assert_snapshot!("cli_usage_spec", spec);
    });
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

    let dir_str = dir.display().to_string();
    let (code, stdout, stderr) =
        run_kiban_bin(&["check", "--dir", &dir_str, "--format", "json", "--no-cache"]);
    assert_eq!(
        code,
        ExitCode::FAILURE,
        "kiban check must fail on external pack error diagnostic (stderr={stderr})"
    );
    let parsed: Value =
        serde_json::from_str(&stdout).expect("kiban check --format json must emit valid JSON");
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

#[test]
fn external_pack_discovery_normalizes_at_prefixed_mounts() {
    let suite = Suite::new("at-prefixed-packs").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");

    repo.file("kiban.luau", r#"use { "@acme/rust", "@verctl" }"#)
        .expect("write kiban.luau");
    repo.file(
        ".pm/kiban/@acme/rust/init.luau",
        r#"rule "acme/at-mount" { lang = "rust", on = "line_comment", pattern = "AT" }"#,
    )
    .expect("write @-prefixed scoped pack");
    repo.file(
        ".pm/kiban/@verctl/init.luau",
        r#"rule "verctl/at-mount" { lang = "rust", on = "line_comment", pattern = "VC" }"#,
    )
    .expect("write @-prefixed flat pack");
    repo.file(
        ".pm/kiban/@/init.luau",
        r#"rule "bad/bare-at" { lang = "rust", on = "line_comment", pattern = "BAD" }"#,
    )
    .expect("write bare @ dir");

    let source =
        CompositePackSource::new(DirectoryPackSource::scan(&[repo.path().join(".pm/kiban")]));
    assert!(
        source.external_pack("@@acme/rust").is_none(),
        "must never double-prefix @-named mount dirs"
    );
    assert!(
        source.external_pack("@").is_none(),
        "bare @ directory must be ignored"
    );

    let plan = evaluate_plan(repo.path(), &source).expect("plan with @-prefixed mounts");
    let rule_ids: Vec<&str> = plan.rules.iter().map(|rule| rule.id.as_str()).collect();
    assert_eq!(
        rule_ids,
        vec!["acme/at-mount", "verctl/at-mount"],
        "@-prefixed mount dirs must normalize to @namespace/name and @name"
    );
}

#[test]
fn external_pack_discovery_resolves_pm_out_of_tree_state_root() {
    let suite = Suite::new("pm-state-root").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    let state_dir = suite.scenario("pm-state").expect("create state dir");
    let env_dir = suite.scenario("env-packs").expect("create env packs");

    assert!(
        pm_state_kiban_root(
            repo.path(),
            PmEnv {
                pm_state_dir: Some(state_dir.path().as_os_str()),
                xdg_state_home: None,
                home: None,
            },
        )
        .is_none(),
        "pm state root must stay absent when repo has no pm.toml"
    );

    repo.file("pm.toml", "version = 1\n")
        .expect("write pm.toml");
    repo.file("kiban.luau", r#"use { "@pmstate/rust", "@shared/win" }"#)
        .expect("write kiban.luau");
    repo.file(
        ".pm/kiban/shared/win/init.luau",
        r#"rule "shared/from-local-pm" { lang = "rust", on = "line_comment", pattern = "LOCAL" }"#,
    )
    .expect("write local .pm/kiban override");
    env_dir
        .file(
            "pmstate/rust/init.luau",
            r#"rule "pmstate/from-env" { lang = "rust", on = "line_comment", pattern = "ENV" }"#,
        )
        .expect("write lower-priority KIBAN_PACKS_DIR fallback");

    let pm_root = pm_state_kiban_root(
        repo.path(),
        PmEnv {
            pm_state_dir: Some(state_dir.path().as_os_str()),
            xdg_state_home: None,
            home: None,
        },
    )
    .expect("pm.toml must resolve out-of-tree pm state kiban root");

    let rel = pm_root
        .strip_prefix(state_dir.path())
        .expect("resolved path must live under PM_STATE_DIR")
        .to_path_buf();
    state_dir
        .file(
            rel.join("pmstate/rust/init.luau"),
            r#"rule "pmstate/from-state" { lang = "rust", on = "line_comment", pattern = "STATE" }"#,
        )
        .expect("write pm state pack");
    state_dir
        .file(
            rel.join("shared/win/init.luau"),
            r#"rule "shared/from-state" { lang = "rust", on = "line_comment", pattern = "SHADOW" }"#,
        )
        .expect("write pm state shadow candidate");

    let env_packs = env::join_paths([env_dir.path()]).expect("join KIBAN_PACKS_DIR");
    let roots = pack_roots_for_repo(
        repo.path(),
        Some(&env_packs),
        None,
        PmEnv {
            pm_state_dir: Some(state_dir.path().as_os_str()),
            xdg_state_home: None,
            home: None,
        },
    );
    let source = CompositePackSource::new(DirectoryPackSource::scan(&roots));
    let plan = evaluate_plan(repo.path(), &source).expect("plan with pm state root");
    let rule_ids: Vec<&str> = plan.rules.iter().map(|rule| rule.id.as_str()).collect();
    assert_eq!(
        rule_ids,
        vec!["pmstate/from-state", "shared/from-local-pm"],
        ".pm/kiban must beat pm state root, which must beat KIBAN_PACKS_DIR"
    );
}

#[test]
fn pm_state_kiban_root_resolves_xdg_and_home_fallbacks() {
    let suite = Suite::new("pm-state-fallbacks").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    let state_dir = suite.scenario("state").expect("create state dir");
    repo.file("pm.toml", "version = 1\n")
        .expect("write pm.toml");

    let xdg_root = pm_state_kiban_root(
        repo.path(),
        PmEnv {
            pm_state_dir: None,
            xdg_state_home: Some(state_dir.path().as_os_str()),
            home: None,
        },
    )
    .expect("XDG_STATE_HOME fallback must resolve");
    assert!(
        xdg_root.starts_with(state_dir.path().join("pm").join("env")),
        "XDG_STATE_HOME fallback must append pm/env/<hash>/kiban"
    );

    let home_root = pm_state_kiban_root(
        repo.path(),
        PmEnv {
            pm_state_dir: None,
            xdg_state_home: None,
            home: Some(state_dir.path().as_os_str()),
        },
    )
    .expect("HOME fallback must resolve");
    assert!(
        home_root.starts_with(
            state_dir
                .path()
                .join(".local")
                .join("state")
                .join("pm")
                .join("env")
        ),
        "HOME fallback must append .local/state/pm/env/<hash>/kiban"
    );
}

#[rstest]
#[case::dot_config_only(&[".config/pm.toml"], true)]
#[case::root_only(&["pm.toml"], true)]
#[case::both_fail_closed(&[".config/pm.toml", "pm.toml"], false)]
fn pm_state_kiban_root_supports_config_dir_and_rejects_dual(
    #[case] files: &[&str],
    #[case] should_resolve: bool,
) {
    let suite = Suite::new("pm-state-dual").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    let state_dir = suite.scenario("state").expect("create state dir");
    for rel in files {
        repo.file(rel, "version = 1\n").expect("write pm manifest");
    }
    let resolved = pm_state_kiban_root(
        repo.path(),
        PmEnv {
            pm_state_dir: Some(state_dir.path().as_os_str()),
            xdg_state_home: None,
            home: None,
        },
    );
    assert_eq!(resolved.is_some(), should_resolve);
}

#[rstest]
#[case::dot_config_file(".config/kiban.luau")]
#[case::dot_config_dir(".config/kiban/init.luau")]
fn discover_config_sources_accepts_dot_config_layouts(#[case] entry: &str) {
    let suite = Suite::new("dot-config-layout").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    repo.file(entry, r#"use { "@std/rust" }"#)
        .expect("write config");
    let sources = discover_config_sources(repo.path()).expect("discover config");
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].display_path, entry);
}

#[rstest]
#[case::single_conflict(".config/kiban.luau", "kiban.luau")]
#[case::dir_conflict(".config/kiban/init.luau", ".kiban/init.luau")]
fn discover_config_sources_rejects_multiple_layouts(#[case] first: &str, #[case] second: &str) {
    let suite = Suite::new("layout-conflict").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    repo.file(first, r#"use { "@std/rust" }"#)
        .expect("write first config");
    repo.file(second, r#"use { "@std/rust" }"#)
        .expect("write second config");
    let err = discover_config_sources(repo.path()).expect_err("must fail closed");
    assert!(
        err.to_string().contains("multiple configuration layouts"),
        "unexpected error: {err}"
    );
}

#[test]
fn discover_config_sources_rejects_empty_dot_config_dir() {
    let suite = Suite::new("empty-dot-config").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    repo.dir(".config/kiban").expect("create empty dir");
    let err = discover_config_sources(repo.path()).expect_err("empty dir must fail");
    assert!(
        err.to_string().contains("contains no .luau files to load"),
        "unexpected error: {err}"
    );
}
