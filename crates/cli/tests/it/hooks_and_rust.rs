use std::{
    env, fs,
    io::{self, Error, Write as _},
    path::Path,
    process::{Command, ExitCode, Output, Stdio},
};

use indoc::{formatdoc, indoc};
use kiban::{
    core::plan::Plan,
    engine::{
        checks::{
            Selector,
            commit_msg::{
                CommentHandling, CommitMsgConfig, validate_commit_message,
                validate_commit_message_with_mode,
            },
            line_span,
        },
        hooks::{SecretScan, run_hook_head, run_hook_pushed},
    },
};
use rstest::rstest;

use crate::common::{Suite, check_dir_with_selectors, render_diagnostics, run_kiban_bin};

fn git(dir: &Path, args: &[&str]) -> io::Result<String> {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Test User")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test User")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err(Error::other(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn init_git_repo(dir: &Path) -> io::Result<()> {
    let _ = git(dir, &["init", "-b", "main"])?;
    let _ = git(dir, &["config", "commit.gpgsign", "false"])?;
    Ok(())
}

#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "shell parameter expansion uses braces"
)]
fn write_stub_mise(bin_dir: &Path) -> io::Result<()> {
    fs::create_dir_all(bin_dir)?;
    let stub_mise = bin_dir.join("mise");
    fs::write(
        &stub_mise,
        indoc! {r#"
            #!/usr/bin/env sh
            set -eu
            if [ "${1:-}" = "settings" ] && [ "${2:-}" = "get" ]; then
              printf '["linux-x64"]\n'
              exit 0
            fi
            if [ "${1:-}" = "lock" ]; then
              if grep -q "drift = true" mise.toml 2>/dev/null; then
                printf 'drifted = true\n' > mise.lock
              fi
              exit 0
            fi
            exit 1
        "#},
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = fs::metadata(&stub_mise)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stub_mise, perms)?;
    }
    Ok(())
}

fn run_lockfile_pre_push(repo_dir: &Path, test_path: &str, stdin_line: &str) -> io::Result<Output> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kiban"))
        .args(["hook", "lockfile", "--pre-push", "--dir"])
        .arg(repo_dir)
        .env("PATH", test_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(stdin_line.as_bytes())?;
    }
    child.wait_with_output()
}

#[rstest]
#[case::feat("feat(engine): add workflow policy rules\n")]
#[case::with_body(indoc! {"
    fix: handle empty stdin

    Body lines stay under 72 characters.
    See https://example.com/very/long/url/that/exceeds/seventy/two/characters/easily

    Signed-off-by: Example Person <example-very-long-address@example.com>
"})]
#[case::merge("Merge branch 'main' into feat/demo\n")]
#[case::with_scissor(indoc! {"
    chore: strip comments
    # Please enter commit message.
    # ------------------------ >8 ------------------------
    This long line after the scissor is ignored completely by git commit.
"})]
fn commit_msg_accepts_valid_messages(#[case] good: &str) {
    let cfg = CommitMsgConfig::from_plan(&Plan::default()).expect("default commit config");
    let diags = validate_commit_message("COMMIT_EDITMSG", good, &cfg);
    let rendered = render_diagnostics(&diags);
    assert!(
        diags.is_empty(),
        "expected valid commit message for {good:?}, got: {rendered}"
    );
}

#[rstest]
#[case::bad_type("invalid: bad type\n", "is not allowed")]
#[case::uppercase_subject("feat: Uppercase subject\n", "capitalized")]
#[case::trailing_period("feat: trailing period.\n", "punctuation")]
#[case::past_tense("feat: added past tense verb\n", "imperative mood")]
#[case::fixup("fixup! feat: old commit\n", "fixup")]
#[case::wip("feat: wip work\n", "WIP")]
#[case::missing_blank(
    indoc! {"
        feat: missing blank line
        Second line immediately follows.
    "},
    "blank line"
)]
#[case::long_body(
    indoc! {"
        feat: body too long

        This body line is intentionally much longer than the seventy two character maximum width.
    "},
    "max length of 72"
)]
fn commit_msg_rejects_invalid_messages(#[case] msg: &str, #[case] expected_needle: &str) {
    let cfg = CommitMsgConfig::from_plan(&Plan::default()).expect("default commit config");
    let diags = validate_commit_message("COMMIT_EDITMSG", msg, &cfg);
    let rendered = render_diagnostics(&diags);
    assert!(
        diags
            .iter()
            .any(|d| d.rule_id == "git/commit-msg" && d.message.contains(expected_needle)),
        "expected {expected_needle:?} for {msg:?}, got: {rendered}"
    );
}

#[test]
fn hooks_head_and_pushed_enforce_checkout_and_commit_messages() {
    let suite = Suite::new("hooks-git").expect("must create suite");
    let repo = suite.scenario("repo").expect("must create scenario");
    init_git_repo(repo.path()).expect("init git");

    repo.file("README.md", "hello\n")
        .expect("must write README");
    git(repo.path(), &["add", "README.md"]).expect("git add");
    git(repo.path(), &["commit", "-m", "feat: initial commit"]).expect("git commit");
    let sha1 = git(repo.path(), &["rev-parse", "HEAD"]).expect("rev-parse");

    let zero = "0000000000000000000000000000000000000000";
    let push_line = format!("refs/heads/main {sha1} refs/heads/main {zero}\n");

    let head_ok = run_hook_head(repo.path(), &push_line).expect("hook head must run");
    assert!(head_ok.is_empty(), "clean HEAD push must pass");

    let pushed_ok = run_hook_pushed(repo.path(), &Plan::default(), &push_line, SecretScan::Skip)
        .expect("hook pushed must run");
    assert!(pushed_ok.is_empty(), "valid commit must pass hook pushed");

    repo.file("README.md", "dirty\n")
        .expect("must dirty README");
    let dirty_diags = run_hook_head(repo.path(), &push_line).expect("hook head must run");
    let has_dirty_readme = dirty_diags
        .iter()
        .filter(|d| d.rule_id == "hooks/head")
        .any(|d| d.message.contains("README.md"));
    assert!(
        has_dirty_readme,
        "dirty tracked file must fail hook head: {dirty_diags:?}"
    );
    git(repo.path(), &["checkout", "--", "README.md"]).expect("git checkout file");

    git(repo.path(), &["checkout", "-b", "other"]).expect("git checkout branch");
    repo.file("other.txt", "data\n").expect("must write other");
    git(repo.path(), &["add", "other.txt"]).expect("git add other");
    git(repo.path(), &["commit", "-m", "Bad commit message."]).expect("git commit bad");
    let bad_sha = git(repo.path(), &["rev-parse", "HEAD"]).expect("rev-parse bad");

    git(repo.path(), &["checkout", "main"]).expect("git checkout main");
    let wrong_branch_line = format!("refs/heads/other {bad_sha} refs/heads/other {zero}\n");
    let wrong_head = run_hook_head(repo.path(), &wrong_branch_line).expect("hook head must run");
    let has_wrong_head = wrong_head
        .iter()
        .filter(|d| d.rule_id == "hooks/head")
        .any(|d| d.message.contains("not the checked-out commit"));
    assert!(
        has_wrong_head,
        "pushing non-HEAD branch must fail hook head: {wrong_head:?}"
    );

    let bad_pushed = run_hook_pushed(
        repo.path(),
        &Plan::default(),
        &wrong_branch_line,
        SecretScan::Skip,
    )
    .expect("hook pushed must run");
    assert!(
        bad_pushed.iter().any(|d| d.rule_id == "git/commit-msg"),
        "hook pushed must flag bad commit message on pushed branch"
    );
}

#[test]
fn hook_lockfile_checks_commits_and_detects_drift_with_stub_mise() {
    let suite = Suite::new("hooks-lockfile").expect("must create suite");
    let repo = suite.scenario("repo").expect("must create scenario");
    let bin_dir = repo.path().join(".stub-bin");
    write_stub_mise(&bin_dir).expect("must write stub mise");

    init_git_repo(repo.path()).expect("init git");
    repo.file("mise.toml", "[tools]\n")
        .expect("must write mise.toml");
    repo.file("mise.ci.toml", "[tools]\n")
        .expect("must write mise.ci.toml");
    repo.file("mise.lock", "clean = true\n")
        .expect("must write mise.lock");
    repo.file(".gitignore", ".stub-bin/\n")
        .expect("must write .gitignore");
    git(
        repo.path(),
        &[
            "add",
            "mise.toml",
            "mise.ci.toml",
            "mise.lock",
            ".gitignore",
        ],
    )
    .expect("git add");
    git(repo.path(), &["commit", "-m", "chore: clean lockfile"]).expect("git commit clean");
    let clean_sha = git(repo.path(), &["rev-parse", "HEAD"]).expect("rev-parse clean");

    let zero = "0000000000000000000000000000000000000000";
    let base_path = env::var("PATH").unwrap_or_default();
    let test_path = format!("{}:{base_path}", bin_dir.display());

    let clean_line = format!("refs/heads/main {clean_sha} refs/heads/main {zero}\n");
    let clean_out = run_lockfile_pre_push(repo.path(), &test_path, &clean_line)
        .expect("run clean lockfile hook");
    assert!(
        clean_out.status.success(),
        "clean lockfile commit must pass: stdout={} stderr={}",
        String::from_utf8_lossy(&clean_out.stdout),
        String::from_utf8_lossy(&clean_out.stderr)
    );

    repo.file(
        "mise.toml",
        indoc! {"
            # drift = true
            [tools]
        "},
    )
    .expect("must update mise.toml");
    git(repo.path(), &["add", "mise.toml"]).expect("git add mise.toml");
    git(repo.path(), &["commit", "-m", "chore: drift lockfile"]).expect("git commit drift");
    let drift_sha = git(repo.path(), &["rev-parse", "HEAD"]).expect("rev-parse drift");

    let drift_line = format!("refs/heads/main {drift_sha} refs/heads/main {clean_sha}\n");
    let drift_out = run_lockfile_pre_push(repo.path(), &test_path, &drift_line)
        .expect("run drift lockfile hook");
    assert!(
        !drift_out.status.success(),
        "drifted lockfile commit must fail"
    );
    let stdout = String::from_utf8_lossy(&drift_out.stdout);
    let missing: Vec<_> = ["hooks/lockfile", "mise.lock"]
        .into_iter()
        .filter(|needle| !stdout.contains(needle))
        .collect();
    assert!(
        missing.is_empty(),
        "expected hooks/lockfile diagnostic missing {missing:?}, got: {stdout}"
    );
}

#[test]
fn rust_toolchain_docs_and_cli_selector_invocation_work_offline() {
    let suite = Suite::new("rust-native-checks").expect("must create suite");
    let repo = suite.scenario("crate").expect("must create scenario");

    let bad_lint_attr = format!("#![allow(clippy::{})]", "pedantic");
    let bad_doc_attr = format!("#![allow(clippy::missing_{})]", "errors_doc");

    repo.file(
        "rust-toolchain.toml",
        indoc! {r#"
            [toolchain]
            channel = "1.88.0"
        "#},
    )
    .expect("must write rust-toolchain.toml");
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-crate"
            version = "0.1.0"
            edition = "2024"
        "#},
    )
    .expect("must write Cargo.toml");
    repo.file(
        "src/lib.rs",
        formatdoc! {"
            {bad_lint_attr}
            {bad_doc_attr}
            pub fn hello() {{}}
        "},
    )
    .expect("must write src/lib.rs");

    let report = check_dir_with_selectors(repo.path(), &["rust/toolchain", "rust/docs"])
        .expect("rust native checks must run");
    let rendered = render_diagnostics(&report.diagnostics);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.rule_id == "rust/toolchain"),
        "expected rust/toolchain violation: {rendered}"
    );
    assert!(
        report
            .diagnostics
            .iter()
            .filter(|d| d.rule_id == "rust/docs")
            .count()
            >= 3,
        "expected docs.rs metadata, doc_cfg, and lint downgrade findings: {rendered}"
    );

    let repo_dir = repo.path().to_string_lossy().into_owned();
    let (code, _stdout, stderr) = run_kiban_bin(&[
        "check",
        "--no-cache",
        "--dir",
        &repo_dir,
        "rust:structure",
        "mise/*",
    ]);
    assert_eq!(
        code,
        ExitCode::SUCCESS,
        "offline selector check must succeed: stderr={stderr}"
    );
}

#[derive(Clone, Copy)]
enum ToolchainOutcome {
    Clean,
    Mismatch,
}

#[rstest]
#[case::string_match(r#"rust = "1.101.0""#, ToolchainOutcome::Clean)]
#[case::table_match(
    r#"rust = { version = "1.101.0", profile = "minimal" }"#,
    ToolchainOutcome::Clean
)]
#[case::array_skips_nightly_match(
    indoc! {r#"
        rust = [
          { version = "nightly-2026-12-25", profile = "minimal" },
          { version = "1.101.0", profile = "minimal" },
        ]
    "#},
    ToolchainOutcome::Clean
)]
#[case::array_mismatch(
    indoc! {r#"
        rust = [
          { version = "nightly-2026-12-25", profile = "minimal" },
          { version = "1.100.1", profile = "minimal" },
        ]
    "#},
    ToolchainOutcome::Mismatch
)]
#[case::non_string_ignored("rust = 101", ToolchainOutcome::Clean)]
fn rust_toolchain_reads_every_mise_rust_tool_shape(
    #[case] mise_rust_entry: &str,
    #[case] expected: ToolchainOutcome,
) {
    let suite = Suite::new("rust-mise-shapes").expect("must create suite");
    let repo = suite.scenario("crate").expect("must create scenario");
    repo.file(
        "mise.toml",
        formatdoc! {"
            [tools]
            {mise_rust_entry}
        "},
    )
    .expect("must write mise.toml");
    repo.file(
        "rust-toolchain.toml",
        indoc! {r#"
            [toolchain]
            channel = "1.101.0"
        "#},
    )
    .expect("must write rust-toolchain.toml");
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo-crate"
            version = "0.1.0"
            edition = "2024"
            rust-version = "1.101.0"
        "#},
    )
    .expect("must write Cargo.toml");

    let report = check_dir_with_selectors(repo.path(), &["rust/toolchain"])
        .expect("rust/toolchain must run");
    let has_finding = report
        .diagnostics
        .iter()
        .any(|d| d.rule_id == "rust/toolchain");
    assert_eq!(
        has_finding,
        matches!(expected, ToolchainOutcome::Mismatch),
        "unexpected rust/toolchain diagnostics: {}",
        render_diagnostics(&report.diagnostics)
    );
}

#[test]
fn review_regressions_selectors_spans_comments_and_base_lockfile() {
    let source = "only one line";
    let eof_span = line_span(source, 99);
    assert!(eof_span.byte_start <= eof_span.byte_end);
    assert_eq!(eof_span.byte_start, source.len());
    assert_eq!(eof_span.byte_end, source.len());

    assert!(Selector::parse("rust*").matches_namespace("rust"));
    assert!(Selector::parse("r*").matches_namespace("rust"));
    assert!(!Selector::parse("go*").matches_namespace("rust"));

    let cfg = CommitMsgConfig::from_plan(&Plan::default()).expect("default commit config");
    let long_tail = "x".repeat(cfg.line_length + 10);
    let long_hash = formatdoc! {"
        fix: keep hash lines

        # {long_tail}
    "};
    assert!(
        validate_commit_message("EDITMSG", &long_hash, &cfg).is_empty(),
        "editor mode must ignore git comment lines"
    );
    assert!(
        !validate_commit_message_with_mode("abc1234", &long_hash, &cfg, CommentHandling::Keep)
            .is_empty(),
        "committed log mode must validate # lines instead of stripping them"
    );

    let suite = Suite::new("base-lockfile").expect("must create suite");
    let repo = suite.scenario("repo").expect("must create scenario");
    let bin_dir = repo.path().join(".stub-bin");
    write_stub_mise(&bin_dir).expect("must write stub mise");

    init_git_repo(repo.path()).expect("init git");
    repo.file(
        "mise.toml",
        indoc! {"
            # drift = true
            [tools]
        "},
    )
    .expect("must write mise.toml");
    repo.file("mise.lock", "clean = true\n")
        .expect("must write mise.lock");
    repo.file(".gitignore", ".stub-bin/\n")
        .expect("must write .gitignore");
    git(
        repo.path(),
        &["add", "mise.toml", "mise.lock", ".gitignore"],
    )
    .expect("git add");
    git(repo.path(), &["commit", "-m", "chore: base-only drift"]).expect("git commit");
    let sha = git(repo.path(), &["rev-parse", "HEAD"]).expect("rev-parse");

    let zero = "0000000000000000000000000000000000000000";
    let base_path = env::var("PATH").unwrap_or_default();
    let test_path = format!("{}:{base_path}", bin_dir.display());
    let line = format!("refs/heads/main {sha} refs/heads/main {zero}\n");
    let out = run_lockfile_pre_push(repo.path(), &test_path, &line).expect("run lockfile");
    assert!(
        !out.status.success(),
        "base mise.toml drift without mise.*.toml profiles must fail"
    );
}
