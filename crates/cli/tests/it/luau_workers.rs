use std::process::ExitCode;
use std::time::Duration;

use insta::assert_snapshot;
use kiban::cli;
use kiban::core::pack::BuiltinPackSource;
use kiban::luau::sandbox::evaluate_plan;
use kiban::luau::worker::{LuauCheckRequest, Phase2Budget, run_luau_checks};

use crate::common::{fixture_dir, render_diagnostics};

#[test]
fn worker_callbacks_preserve_upvalues_run_in_parallel_and_emit_github_annotations() {
    let dir = fixture_dir("workers/callbacks");
    let plan = evaluate_plan(&dir, &BuiltinPackSource).expect("workers/callbacks plan must parse");
    let check_ids: Vec<String> = plan.checks.iter().map(|c| c.id.clone()).collect();
    let repo_files = vec![
        "config.toml".to_owned(),
        "data.json".to_owned(),
        "workflow.yml".to_owned(),
    ];

    let diagnostics = run_luau_checks(&LuauCheckRequest {
        repo_root: &dir,
        plan: &plan,
        pack_source: &BuiltinPackSource,
        check_ids: &check_ids,
        repo_files: &repo_files,
        budget: Phase2Budget::default(),
    })
    .expect("parallel Phase 2 callbacks must succeed");

    assert_snapshot!(
        "worker_callbacks_diagnostics",
        render_diagnostics(&diagnostics)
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
            "github".into(),
            "--no-cache".into(),
        ],
        &mut out,
        &mut err,
    );
    assert_eq!(
        code,
        ExitCode::FAILURE,
        "CLI check must fail when callback reports an error"
    );
    assert!(err.is_empty(), "stderr must stay empty");
    let rendered = String::from_utf8(out).expect("stdout must be UTF-8");
    assert_snapshot!("worker_callbacks_github", rendered);
}

#[test]
fn worker_aborts_on_plan_drift() {
    let dir = fixture_dir("workers/callbacks");
    let mut drifted_plan =
        evaluate_plan(&dir, &BuiltinPackSource).expect("workers/callbacks plan must parse");
    drifted_plan.checks.pop();

    let check_ids = vec!["custom:inspect".to_owned()];
    let result = run_luau_checks(&LuauCheckRequest {
        repo_root: &dir,
        plan: &drifted_plan,
        pack_source: &BuiltinPackSource,
        check_ids: &check_ids,
        repo_files: &[],
        budget: Phase2Budget::default(),
    });
    assert!(
        result
            .as_ref()
            .err()
            .is_some_and(|err| err.to_string().contains("Plan drift detected")),
        "worker must abort when re-evaluated checks diverge from Phase 1 Plan: {result:?}"
    );
}

#[test]
fn worker_enforces_phase2_cpu_cap() {
    let dir = fixture_dir("workers/cpu-cap");
    let plan = evaluate_plan(&dir, &BuiltinPackSource).expect("workers/cpu-cap plan must parse");
    let check_ids = vec!["custom:spin".to_owned()];

    let result = run_luau_checks(&LuauCheckRequest {
        repo_root: &dir,
        plan: &plan,
        pack_source: &BuiltinPackSource,
        check_ids: &check_ids,
        repo_files: &[],
        budget: Phase2Budget {
            cpu_cap: Duration::from_millis(25),
            wall_timeout: Duration::from_secs(5),
        },
    });
    assert!(
        result
            .as_ref()
            .err()
            .is_some_and(|err| err.to_string().contains("Phase 2 CPU budget exceeded")),
        "infinite loop in Phase 2 callback must trip CPU cap: {result:?}"
    );
}
