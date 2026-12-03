use std::path::{Path, PathBuf};
use std::process::{self, ExitCode};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, fs, io};

use kiban::cli;
use kiban::core::cache::CacheMode;
use kiban::core::pack::BuiltinPackSource;
use kiban::engine::engine::{CheckOptions, run_check};
use kiban::engine::files::FileScope;
use kiban::luau::sandbox::evaluate_plan;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempRepo {
    root: PathBuf,
}

impl TempRepo {
    fn from_fixture(name: &str) -> io::Result<Self> {
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join(name);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = env::temp_dir().join(format!("kiban-parity-{name}-{}-{seq}", process::id()));
        let _ = fs::remove_dir_all(&root);
        copy_stripping_fixture_suffix(&src, &root)?;
        Ok(Self { root })
    }

    fn path(&self) -> &Path {
        &self.root
    }
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn copy_stripping_fixture_suffix(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let raw_name = entry.file_name();
        let raw_str = raw_name.to_string_lossy();
        let target_name = raw_str.strip_suffix(".fixture").unwrap_or(&raw_str);
        let target_path = dst.join(target_name);
        if path.is_dir() {
            copy_stripping_fixture_suffix(&path, &target_path)?;
        } else {
            fs::copy(&path, &target_path)?;
        }
    }
    Ok(())
}

fn count_rule(ids: &[&str], rule_id: &str) -> usize {
    ids.iter().filter(|&&id| id == rule_id).count()
}

#[test]
fn std_rust_remaining_five_rules_match_parity_fixtures() {
    let repo = TempRepo::from_fixture("parity-rust").expect("must materialize parity-rust");
    let plan = evaluate_plan(repo.path(), &BuiltinPackSource).expect("plan must evaluate");
    let report = run_check(
        repo.path(),
        &plan,
        &CheckOptions {
            scope: FileScope::All,
            cache_mode: CacheMode::Disabled,
            cache_file: None,
        },
    )
    .expect("parity-rust check must succeed");

    assert!(
        report
            .diagnostics
            .iter()
            .all(|d| d.path == "src/invalid.rs"),
        "valid, assets, and test files must produce zero findings: {:?}",
        report.diagnostics
    );

    let ids: Vec<&str> = report
        .diagnostics
        .iter()
        .map(|d| d.rule_id.as_str())
        .collect();
    assert_eq!(
        count_rule(&ids, "rust/long-inline-snapshot"),
        1,
        "must flag 11-line inline snapshot only: {ids:?}"
    );
    assert_eq!(
        count_rule(&ids, "rust/serde-buffered-input"),
        4,
        "must flag enum tag, enum untagged, variant untagged, and struct flatten: {ids:?}"
    );
    assert_eq!(
        count_rule(&ids, "rust/include-placement"),
        8,
        "must flag non-asset, non-test, non-OUT_DIR includes: {ids:?}"
    );
    assert_eq!(
        count_rule(&ids, "rust/include-parent-path"),
        4,
        "must flag .., split dot segments, computed env!, and absolute paths: {ids:?}"
    );
    assert_eq!(
        count_rule(&ids, "rust/concat-manifest-dir"),
        2,
        "must flag CARGO_MANIFEST_DIR includes outside test code: {ids:?}"
    );
}

#[test]
fn std_shell_rules_match_parity_fixtures() {
    let repo = TempRepo::from_fixture("parity-shell").expect("must materialize parity-shell");
    let plan = evaluate_plan(repo.path(), &BuiltinPackSource).expect("plan must evaluate");
    let report = run_check(
        repo.path(),
        &plan,
        &CheckOptions {
            scope: FileScope::All,
            cache_mode: CacheMode::Disabled,
            cache_file: None,
        },
    )
    .expect("parity-shell check must succeed");

    assert!(
        report
            .diagnostics
            .iter()
            .all(|d| d.path == "mise-tasks/invalid.sh" || d.path == "scripts/invalid.sh"),
        "valid scripts, mise-tasks/lib/, and .config/mise/scripts/ must pass: {:?}",
        report.diagnostics
    );

    let ids: Vec<&str> = report
        .diagnostics
        .iter()
        .map(|d| d.rule_id.as_str())
        .collect();
    assert_eq!(
        count_rule(&ids, "shell/mise-task-no-inline-mise-env"),
        2,
        "must flag inline MISE_ENV assignments in mise-tasks/: {ids:?}"
    );
    assert_eq!(
        count_rule(&ids, "shell/mise-task-usage-spec"),
        5,
        "must flag $1, shift, getopts, $#, and usage: $0 in mise-tasks/: {ids:?}"
    );
    assert_eq!(
        count_rule(&ids, "shell/no-code-heredoc"),
        3,
        "must flag interpreter heredocs and source-file redirects: {ids:?}"
    );
    assert_eq!(
        count_rule(&ids, "shell/no-embedded-language"),
        3,
        "must flag inline awk, python -c, and node -e: {ids:?}"
    );
}

#[test]
fn std_nix_rules_match_parity_fixtures() {
    let repo = TempRepo::from_fixture("parity-nix").expect("must materialize parity-nix");
    let plan = evaluate_plan(repo.path(), &BuiltinPackSource).expect("plan must evaluate");
    let report = run_check(
        repo.path(),
        &plan,
        &CheckOptions {
            scope: FileScope::All,
            cache_mode: CacheMode::Disabled,
            cache_file: None,
        },
    )
    .expect("parity-nix check must succeed");

    assert!(
        report.diagnostics.iter().all(|d| d.path == "invalid.nix"),
        "valid.nix must produce zero findings: {:?}",
        report.diagnostics
    );

    let ids: Vec<&str> = report
        .diagnostics
        .iter()
        .map(|d| d.rule_id.as_str())
        .collect();
    assert_eq!(
        count_rule(&ids, "nix/no-escaped-quote"),
        2,
        "must flag escaped-quote Nix strings without other escapes: {ids:?}"
    );
    assert_eq!(
        count_rule(&ids, "nix/no-inline-shell"),
        4,
        "must flag writeShellScript, writeShellApplication, postInstall, and runCommand: {ids:?}"
    );
    assert_eq!(
        count_rule(&ids, "nix/no-parent-path"),
        2,
        "must flag ../ and ../../ Nix path expressions: {ids:?}"
    );
}

#[test]
fn cli_check_fix_rewrites_rust_and_nix_escaped_quotes_atomically() {
    let repo = TempRepo::from_fixture("autofix").expect("must materialize autofix");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = cli::run(
        [
            "kiban".into(),
            "check".into(),
            "--dir".into(),
            repo.path().display().to_string(),
            "--fix".into(),
            "--no-cache".into(),
        ],
        &mut out,
        &mut err,
    );

    assert_eq!(
        code,
        ExitCode::SUCCESS,
        "kiban check --fix must exit 0 after resolving all fixable diagnostics (stdout={}, stderr={})",
        String::from_utf8_lossy(&out),
        String::from_utf8_lossy(&err)
    );
    assert!(err.is_empty(), "stderr must stay empty on --fix");

    let fixed_rs = fs::read_to_string(repo.path().join("src/fixable.rs"))
        .expect("fixed Rust file must be readable");
    assert!(
        fixed_rs.contains(r##"r#"{"a": 1}"#"##) && fixed_rs.contains(r##"r#"say "hello""#"##),
        "Rust escaped quotes must be rewritten to raw strings: {fixed_rs}"
    );

    let fixed_nix = fs::read_to_string(repo.path().join("default.nix"))
        .expect("fixed Nix file must be readable");
    assert!(
        fixed_nix.contains(r#"''say "hello"''"#)
            && fixed_nix.contains(r#"''mkdir "$out" && ${lib.getOutput "dev" k}/vmlinux''"#),
        "Nix escaped quotes must be rewritten to indented strings: {fixed_nix}"
    );
}
