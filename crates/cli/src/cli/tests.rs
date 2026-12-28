#[cfg(unix)]
use std::fs::Permissions;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::{fs, path::Path};

use clap::{CommandFactory as _, Parser as _};
use ctl_core::{fixture::Suite, parser};
use kiban_core::plan::{
    ArtifactsConfig, AuditLevel, CompilerJsonFormat, GuardToggle, HistoryCliOverrides,
};
use rstest::rstest;

use super::{
    Cli, Command, GitPresence, WalkBoundaries, WalkPosition, build_app, discover_repo_root,
    private_io,
};

#[test]
fn cli_debug_assert_and_catalog() {
    parser::verify::<Cli>();
    let _ = Cli::command();
    let catalog = build_app().catalog();
    assert_eq!(catalog.name, "kiban", "catalog carries binary name");
    assert!(catalog.command(&["check"]).is_some(), "check in catalog");
    assert!(catalog.command(&["plan"]).is_some(), "plan in catalog");
}

#[rstest]
#[case::defaults(
    &["kiban", "check"],
    HistoryCliOverrides {
        co_change: GuardToggle::Inherit,
        co_change_window: None,
        migration_guard: GuardToggle::Inherit,
    },
    false
)]
#[case::enable_all(
    &["kiban", "check", "--co-change", "--co-change-window", "200", "--migration-guard", "--require-evidence"],
    HistoryCliOverrides {
        co_change: GuardToggle::ForceOn,
        co_change_window: Some(200),
        migration_guard: GuardToggle::ForceOn,
    },
    true
)]
#[case::disable_overrides_enable(
    &["kiban", "check", "--co-change", "--no-co-change", "--migration-guard", "--no-migration-guard"],
    HistoryCliOverrides {
        co_change: GuardToggle::ForceOff,
        co_change_window: None,
        migration_guard: GuardToggle::ForceOff,
    },
    false
)]
fn check_history_cli_flags_parse_with_override_order(
    #[case] argv: &[&str],
    #[case] expected: HistoryCliOverrides,
    #[case] expected_require_evidence: bool,
) {
    let parsed = Cli::try_parse_from(argv).expect("parse check history flags");
    let Command::Check(check_args) = parsed.command else {
        panic!("expected Check command");
    };
    assert_eq!(
        HistoryCliOverrides::from(check_args.history),
        expected,
        "history overrides"
    );
    assert_eq!(
        check_args.require_evidence, expected_require_evidence,
        "require_evidence flag"
    );
}

#[test]
fn discover_repo_root_falls_back_to_git_root_or_cwd() {
    let suite = Suite::new("cli-discover-git");
    let repo = suite.scenario("repo");
    repo.file(".git/HEAD", "ref: refs/heads/main\n");
    let nested = repo
        .file("crates/sub/lib.rs", "")
        .parent()
        .map(Path::to_path_buf);
    let expected = fs::canonicalize(repo.path()).expect("canonicalize repo");
    assert_eq!(discover_repo_root(&nested.expect("nested dir")), expected);

    let missing = repo.path().join("does-not-exist");
    assert_eq!(discover_repo_root(&missing), missing);
}

#[test]
fn walk_boundaries_enforce_stop_conditions() {
    let suite = Suite::new("cli-walk-boundaries");
    let root = suite.scenario("root");
    root.file("home/.git/HEAD", "ref: refs/heads/main\n");
    root.file("temp/keep", "");
    root.file("child/keep", "");
    let canon_home = fs::canonicalize(root.join("home")).expect("canonical home");
    let canon_temp = fs::canonicalize(root.join("temp")).expect("canonical temp");
    let canon_child = fs::canonicalize(root.join("child")).expect("canonical child");
    let marker = canon_home.join(".git");

    #[cfg(unix)]
    let process_uid = private_io::current_uid();
    let bounds = WalkBoundaries {
        home: Some(canon_home.clone()),
        temp: Some(canon_temp.clone()),
        #[cfg(unix)]
        process_uid,
    };

    assert!(bounds.should_probe(
        &canon_child,
        &marker,
        WalkPosition::Start,
        GitPresence::Absent
    ));
    assert!(!bounds.should_probe(
        Path::new("/"),
        &marker,
        WalkPosition::Ancestor,
        GitPresence::Absent
    ));
    assert!(!bounds.should_probe(
        &canon_temp,
        &marker,
        WalkPosition::Ancestor,
        GitPresence::Absent
    ));
    assert!(!bounds.should_probe(
        &canon_home,
        &marker,
        WalkPosition::Ancestor,
        GitPresence::Absent
    ));
    assert!(bounds.should_probe(
        &canon_home,
        &marker,
        WalkPosition::Ancestor,
        GitPresence::Present
    ));

    #[cfg(unix)]
    {
        fs::set_permissions(&canon_child, Permissions::from_mode(0o777)).expect("chmod 0777");
        assert!(!bounds.should_probe(
            &canon_child,
            &marker,
            WalkPosition::Ancestor,
            GitPresence::Absent
        ));
    }
}

#[test]
fn nested_ignore_cli_flags_and_env_bindings_validate_properly() {
    let parsed = Cli::try_parse_from([
        "kiban",
        "check",
        "--nested-ignore",
        "--nested-ignore-file",
        ".lintignore",
        "--nested-ignore-max-depth",
        "3",
    ])
    .expect("parse nested ignore flags");
    let Command::Check(args) = parsed.command else {
        panic!("expected check subcommand");
    };
    let ov = args
        .nested_ignore
        .resolve_override()
        .expect("valid override");
    assert_eq!(ov.enabled, Some(true));
    assert_eq!(ov.filename.as_deref(), Some(".lintignore"));
    assert_eq!(ov.max_depth, Some(3));

    let disabled = Cli::try_parse_from(["kiban", "check", "--no-nested-ignore"])
        .expect("parse --no-nested-ignore");
    let Command::Check(dis_args) = disabled.command else {
        panic!("expected check subcommand");
    };
    assert_eq!(
        dis_args
            .nested_ignore
            .resolve_override()
            .expect("valid disable")
            .enabled,
        Some(false)
    );

    assert!(
        Cli::try_parse_from(["kiban", "check", "--nested-ignore", "--no-nested-ignore"]).is_err(),
        "--nested-ignore and --no-nested-ignore must conflict"
    );

    let bad_file =
        Cli::try_parse_from(["kiban", "check", "--nested-ignore-file", "a/.kibanignore"])
            .expect("clap parses string before semantic check");
    let Command::Check(bad_args) = bad_file.command else {
        panic!("expected check subcommand");
    };
    assert!(
        bad_args.nested_ignore.resolve_override().is_err(),
        "path separator in --nested-ignore-file must fail validation"
    );

    let cmd = Cli::command();
    let check_cmd = cmd.find_subcommand("check").expect("check subcommand");
    let file_env = check_cmd
        .get_arguments()
        .find(|arg| arg.get_long() == Some("nested-ignore-file"))
        .and_then(|arg| arg.get_env())
        .and_then(|val| val.to_str());
    let depth_env = check_cmd
        .get_arguments()
        .find(|arg| arg.get_long() == Some("nested-ignore-max-depth"))
        .and_then(|arg| arg.get_env())
        .and_then(|val| val.to_str());
    let disable_env = check_cmd
        .get_arguments()
        .find(|arg| arg.get_long() == Some("no-nested-ignore"))
        .and_then(|arg| arg.get_env());
    assert_eq!(file_env, Some("KIBAN_NESTED_IGNORE_FILE"));
    assert_eq!(depth_env, Some("KIBAN_NESTED_IGNORE_MAX_DEPTH"));
    assert_eq!(disable_env, None, "--no-* flags stay unbound from env");
}

#[test]
fn check_artifact_flags_repeat_and_override_config_order() {
    let parsed = Cli::try_parse_from([
        "kiban",
        "check",
        "--scip",
        "a.scip",
        "--scip",
        "b.scip",
        "--lookup-table",
        "syms.lookup.json",
        "--compiler-json",
        "cargo:target/cargo.json",
        "--compiler-json",
        "tsc:dist/tsc.json",
        "--on-stale-artifact",
        "error",
        "--on-missing-artifact",
        "ignore",
        "--require-evidence",
    ])
    .expect("parse repeatable artifact flags");

    let Command::Check(check_args) = parsed.command else {
        panic!("expected check command");
    };
    assert!(check_args.require_evidence, "require_evidence set");
    let cli_ov = check_args
        .artifacts
        .into_overrides()
        .expect("valid overrides");

    let base = ArtifactsConfig {
        scip: vec!["from-luau.scip".to_owned()],
        on_stale: AuditLevel::Warn,
        on_missing: AuditLevel::Error,
        ..ArtifactsConfig::default()
    };
    let effective = base.with_cli_overrides(cli_ov);
    assert_eq!(
        effective.scip,
        vec!["from-luau.scip", "a.scip", "b.scip"],
        "CLI appends repeatable --scip after Luau config"
    );
    assert_eq!(
        effective.lookup_tables,
        vec!["syms.lookup.json"],
        "CLI lookup table preserved"
    );
    assert_eq!(
        effective.compiler_json.len(),
        2,
        "repeatable --compiler-json parsed"
    );
    assert_eq!(
        effective.compiler_json[0].format,
        CompilerJsonFormat::Cargo,
        "first compiler_json format"
    );
    assert_eq!(
        effective.compiler_json[1].format,
        CompilerJsonFormat::Tsc,
        "second compiler_json format"
    );
    assert_eq!(
        effective.on_stale,
        AuditLevel::Error,
        "CLI --on-stale-artifact overrides Luau warn"
    );
    assert_eq!(
        effective.on_missing,
        AuditLevel::Ignore,
        "CLI --on-missing-artifact overrides Luau error"
    );
}

#[test]
fn task_queue_cli_flags_and_env_bindings_validate_properly() {
    let parsed = Cli::try_parse_from([
        "kiban",
        "check",
        "--task-queue",
        "--task-source",
        "tasks.yaml",
        "--task-source",
        "queue.json",
    ])
    .expect("parse task-queue flags");
    let Command::Check(args) = parsed.command else {
        panic!("expected check subcommand");
    };
    let ov = args.task_queue.resolve_override().expect("valid override");
    assert_eq!(ov.toggle, GuardToggle::ForceOn);
    assert_eq!(ov.sources, vec!["tasks.yaml", "queue.json"]);

    let disabled =
        Cli::try_parse_from(["kiban", "check", "--no-task-queue"]).expect("parse --no-task-queue");
    let Command::Check(dis_args) = disabled.command else {
        panic!("expected check subcommand");
    };
    assert_eq!(
        dis_args
            .task_queue
            .resolve_override()
            .expect("valid disable")
            .toggle,
        GuardToggle::ForceOff
    );

    assert!(
        Cli::try_parse_from(["kiban", "check", "--task-queue", "--no-task-queue"]).is_err(),
        "--task-queue and --no-task-queue must conflict"
    );

    let bad = Cli::try_parse_from(["kiban", "check", "--task-source", "  "])
        .expect("clap parses string before validation");
    let Command::Check(bad_args) = bad.command else {
        panic!("expected check subcommand");
    };
    assert!(
        bad_args.task_queue.resolve_override().is_err(),
        "blank --task-source must fail validation"
    );

    let cmd = Cli::command();
    let check_cmd = cmd.find_subcommand("check").expect("check subcommand");
    let enable_env = check_cmd
        .get_arguments()
        .find(|arg| arg.get_long() == Some("task-queue"))
        .and_then(|arg| arg.get_env())
        .and_then(|val| val.to_str());
    let source_env = check_cmd
        .get_arguments()
        .find(|arg| arg.get_long() == Some("task-source"))
        .and_then(|arg| arg.get_env())
        .and_then(|val| val.to_str());
    let disable_env = check_cmd
        .get_arguments()
        .find(|arg| arg.get_long() == Some("no-task-queue"))
        .and_then(|arg| arg.get_env());
    assert_eq!(enable_env, Some("KIBAN_TASK_QUEUE"));
    assert_eq!(source_env, Some("KIBAN_TASK_SOURCE"));
    assert_eq!(disable_env, None, "--no-task-queue stays unbound from env");
}
