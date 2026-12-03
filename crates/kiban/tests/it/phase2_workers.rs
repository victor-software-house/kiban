use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use kiban::cli;
use kiban::core::pack::BuiltinPackSource;
use kiban::core::plan::Severity;
use kiban::luau::sandbox::evaluate_plan;
use kiban::luau::worker::{LuauCheckRequest, Phase2Budget, run_luau_checks};

fn fixture_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

#[test]
fn worker_callbacks_preserve_upvalues_run_in_parallel_and_emit_github_annotations() {
    let dir = fixture_dir("worker-callbacks");
    let plan = evaluate_plan(&dir, &BuiltinPackSource).expect("worker-callbacks plan must parse");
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

    assert_eq!(
        diagnostics.len(),
        2,
        "both custom checks must emit diagnostics: {diagnostics:?}"
    );
    assert_eq!(diagnostics[0].path, "config.toml", "sorted path first");
    assert_eq!(
        diagnostics[0].severity,
        Severity::Warn,
        "secondary check emits warn"
    );
    assert_eq!(diagnostics[1].path, "data.json", "sorted path second");
    assert_eq!(
        diagnostics[1].severity,
        Severity::Error,
        "primary check emits error"
    );
    assert!(
        diagnostics[1].message.contains("phase1-upvalue"),
        "Phase 1 local upvalue must stay captured: {}",
        diagnostics[1].message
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
    assert!(
        rendered.contains("::error file=data.json,line=2,col=3,endLine=2,endColumn=3,title=custom%3Ainspect::verified upvalue phase1-upvalue"),
        "must render valid GitHub ::error annotation: {rendered}"
    );
    assert!(
        rendered.contains("::warning file=config.toml,line=1,col=1,endLine=1,endColumn=1,title=custom%3Asecondary::confined fs rejected parent escape"),
        "must render valid GitHub ::warning annotation: {rendered}"
    );
}

#[test]
fn worker_aborts_on_plan_drift() {
    let dir = fixture_dir("worker-callbacks");
    let mut drifted_plan =
        evaluate_plan(&dir, &BuiltinPackSource).expect("worker-callbacks plan must parse");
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
    let dir = fixture_dir("worker-cpu-cap");
    let plan = evaluate_plan(&dir, &BuiltinPackSource).expect("worker-cpu-cap plan must parse");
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
