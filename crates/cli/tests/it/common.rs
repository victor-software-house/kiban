pub(crate) mod env;
pub(crate) mod lsp;

use std::{
    fmt::Write as _,
    fs,
    io::{self, Error, ErrorKind},
    path::{Component, Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

use ctl_core::fixture::Suite as FixtureSuite;
use insta::Settings;
use kiban::{
    core::{
        cache::CacheMode,
        diagnostic::Diagnostic,
        error::KibanError,
        pack::BuiltinPackSource,
        plan::{Plan, Severity},
    },
    engine::{
        checks::Selector,
        engine::{CheckOptions, CheckReport, run_check},
        files::FileScope,
    },
    luau::{loader::has_config, sandbox::evaluate_plan},
};
use rstest::Context;

pub(crate) fn fixture_dir(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(rel)
}

pub(crate) fn repo_root() -> Option<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir.parent()?.parent().map(Path::to_path_buf)
}

pub(crate) const KIBAN_BIN: &str = env!("CARGO_BIN_EXE_kiban");

pub(crate) fn kiban_cmd() -> Command {
    let mut cmd = Command::new(KIBAN_BIN);
    cmd.env_remove("GITHUB_ACTIONS").stdin(Stdio::null());
    cmd
}

pub(crate) fn run_kiban_bin(args: &[&str]) -> (ExitCode, String, String) {
    run_kiban_exec(None, args, &[])
}

pub(crate) fn run_kiban_bin_in(cwd: &Path, args: &[&str]) -> (ExitCode, String, String) {
    run_kiban_exec(Some(cwd), args, &[])
}

pub(crate) fn run_kiban_bin_with_env(
    args: &[&str],
    envs: &[(&str, &str)],
) -> (ExitCode, String, String) {
    run_kiban_exec(None, args, envs)
}

#[expect(
    clippy::expect_used,
    reason = "integration test helper fails the test if the compiled kiban binary cannot spawn"
)]
fn run_kiban_exec(
    cwd: Option<&Path>,
    args: &[&str],
    envs: &[(&str, &str)],
) -> (ExitCode, String, String) {
    let mut cmd = kiban_cmd();
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (key, val) in envs {
        cmd.env(key, val);
    }
    let output = cmd.args(args).output().expect("spawn kiban binary");
    let raw_code = output.status.code().unwrap_or(1);
    let code = ExitCode::from(u8::try_from(raw_code).unwrap_or(1));
    (
        code,
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

pub(crate) fn check_dir(dir: &Path) -> Result<CheckReport, KibanError> {
    check_dir_with_selectors(dir, &[])
}

pub(crate) fn check_dir_with_selectors(
    dir: &Path,
    selectors: &[&str],
) -> Result<CheckReport, KibanError> {
    let plan = if has_config(dir) {
        evaluate_plan(dir, &BuiltinPackSource)?
    } else {
        Plan::default()
    };
    run_check(
        dir,
        &plan,
        &CheckOptions {
            scope: FileScope::All,
            cache_mode: CacheMode::Disabled,
            cache_file: None,
            remote_cache: None,
            selectors: selectors.iter().map(|s| Selector::parse(s)).collect(),
            ..CheckOptions::default()
        },
    )
}

pub(crate) fn render_diagnostics(diagnostics: &[Diagnostic]) -> String {
    let mut out = String::new();
    for diag in diagnostics {
        let level = match diag.severity {
            Severity::Error => "error",
            Severity::Warn => "warn",
            Severity::Off => "off",
        };
        let _ = writeln!(
            out,
            "{}:{}:{} [{level}] {}: {}",
            diag.path, diag.span.line, diag.span.column, diag.rule_id, diag.message
        );
        if let Some(fix) = &diag.fix {
            let _ = writeln!(out, "  fix: {}", fix.replacement);
        }
    }
    out
}

pub(crate) fn case_settings(ctx: &Context) -> Settings {
    let mut settings = Settings::clone_current();
    if let Some(desc) = ctx.description {
        settings.set_snapshot_suffix(desc);
    }
    settings.set_omit_expression(true);
    settings
}

pub(crate) fn repo_filtered_settings(repo_root: &Path) -> Settings {
    let mut settings = Settings::clone_current();
    let raw = repo_root.display().to_string();
    settings.add_filter(&escape_regex_literal(&raw), "<REPO>");
    if let Ok(canon) = fs::canonicalize(repo_root) {
        let canon_str = canon.display().to_string();
        if canon_str != raw {
            settings.add_filter(&escape_regex_literal(&canon_str), "<REPO>");
        }
    }
    settings.set_omit_expression(true);
    settings
}

fn escape_regex_literal(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        if matches!(
            ch,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub(crate) struct Suite {
    prefix: String,
}

impl Suite {
    #[expect(
        clippy::unnecessary_wraps,
        reason = "keeps fallible Suite::new signature across integration tests"
    )]
    pub(crate) fn new(name: &str) -> io::Result<Self> {
        Ok(Self {
            prefix: format!("kiban-{name}"),
        })
    }

    pub(crate) fn scenario(&self, label: &str) -> io::Result<Scenario> {
        let suite = FixtureSuite::new(&format!("{}-{label}", self.prefix));
        let repo = suite.root().path().join("repo");
        let cache = suite.root().path().join("cache");
        fs::create_dir_all(&repo)?;
        fs::create_dir_all(&cache)?;
        Ok(Scenario {
            _base: suite,
            repo,
            cache,
        })
    }
}

pub(crate) struct Scenario {
    _base: FixtureSuite,
    repo: PathBuf,
    cache: PathBuf,
}

impl Scenario {
    pub(crate) fn path(&self) -> &Path {
        &self.repo
    }

    pub(crate) fn cache_file(&self) -> PathBuf {
        self.cache.join("eval.json")
    }

    pub(crate) fn dir(&self, rel: impl AsRef<Path>) -> io::Result<PathBuf> {
        let target = self.confined(rel.as_ref())?;
        fs::create_dir_all(&target)?;
        Ok(target)
    }

    pub(crate) fn file(
        &self,
        rel: impl AsRef<Path>,
        body: impl AsRef<[u8]>,
    ) -> io::Result<PathBuf> {
        let target = self.confined(rel.as_ref())?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&target, body)?;
        Ok(target)
    }

    #[cfg(unix)]
    pub(crate) fn executable(
        &self,
        rel: impl AsRef<Path>,
        body: impl AsRef<[u8]>,
    ) -> io::Result<PathBuf> {
        use std::{fs::Permissions, os::unix::fs::PermissionsExt};

        let target = self.confined(rel.as_ref())?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut tmp_name = target.file_name().unwrap_or_default().to_os_string();
        tmp_name.push(".tmp-exec");
        let tmp = target.with_file_name(tmp_name);
        fs::write(&tmp, body)?;
        fs::set_permissions(&tmp, Permissions::from_mode(0o755))?;
        fs::rename(&tmp, &target)?;
        Ok(target)
    }

    pub(crate) fn copy_fixture_dir(&self, fixture_rel: &str) -> io::Result<()> {
        let src = fixture_dir(fixture_rel);
        copy_tree(&src, &self.repo)
    }

    pub(crate) fn read(&self, rel: impl AsRef<Path>) -> io::Result<String> {
        let target = self.confined(rel.as_ref())?;
        fs::read_to_string(&target)
    }

    pub(crate) fn remove(&self, rel: impl AsRef<Path>) -> io::Result<()> {
        let target = self.confined(rel.as_ref())?;
        fs::remove_file(&target)
    }

    fn confined(&self, rel: &Path) -> io::Result<PathBuf> {
        if !rel
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!("{} must stay inside the scenario root", rel.display()),
            ));
        }
        Ok(self.repo.join(rel))
    }
}

pub(crate) fn copy_tree(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
            #[cfg(unix)]
            {
                let perms = fs::metadata(&from)?.permissions();
                fs::set_permissions(&to, perms)?;
            }
        }
    }
    Ok(())
}

/// Temp repo builder for tests.
pub(crate) struct Fixture {
    _suite: Suite,
    scenario: Scenario,
}

#[expect(clippy::expect_used, reason = "integration test fixture helper")]
impl Fixture {
    pub(crate) fn new(name: &str) -> Self {
        let suite = Suite::new(name).expect("create test suite");
        let scenario = suite.scenario("case").expect("create test scenario");
        Self {
            _suite: suite,
            scenario,
        }
    }

    pub(crate) fn with_luau(name: &str, luau: &str) -> Self {
        Self::new(name).file("kiban.luau", luau)
    }

    pub(crate) fn rust(name: &str) -> Self {
        Self::with_luau(name, r#"use { "@std/rust" }"#)
    }

    pub(crate) fn file(self, rel: impl AsRef<Path>, body: impl AsRef<[u8]>) -> Self {
        self.scenario.file(rel, body).expect("write fixture file");
        self
    }

    pub(crate) fn check(&self) -> CheckReport {
        self.try_check().expect("kiban check")
    }

    pub(crate) fn try_check(&self) -> Result<CheckReport, KibanError> {
        check_dir(self.scenario.path())
    }

    pub(crate) fn expect_plan_err(&self) -> String {
        self.try_check()
            .expect_err("expected plan error")
            .to_string()
    }
}

/// Rule checks on [`CheckReport`].
pub(crate) trait ReportExt {
    fn rule_diags(&self, rule_id: &str) -> Vec<&Diagnostic>;
    fn assert_no_rule(&self, rule_id: &str);
    fn assert_single_rule(&self, rule_id: &str, severity: Severity, needle: &str);
    fn assert_has_rule(&self, rule_id: &str, severity: Severity, needle: &str);
}

impl ReportExt for CheckReport {
    fn rule_diags(&self, rule_id: &str) -> Vec<&Diagnostic> {
        self.diagnostics
            .iter()
            .filter(|diag| diag.rule_id == rule_id)
            .collect()
    }

    fn assert_no_rule(&self, rule_id: &str) {
        let matches = self.rule_diags(rule_id);
        assert!(
            matches.is_empty(),
            "expected zero {rule_id} diagnostics, got: {matches:?}"
        );
    }

    fn assert_single_rule(&self, rule_id: &str, severity: Severity, needle: &str) {
        let matches = self.rule_diags(rule_id);
        assert_eq!(
            matches.len(),
            1,
            "expected 1 {rule_id} diagnostic, got: {matches:?}"
        );
        assert_eq!(
            matches[0].severity, severity,
            "unexpected severity: {matches:?}"
        );
        assert!(
            matches[0].message.contains(needle),
            "expected {needle:?} in {:?}",
            matches[0].message
        );
    }

    fn assert_has_rule(&self, rule_id: &str, severity: Severity, needle: &str) {
        let matches = self.rule_diags(rule_id);
        assert!(
            matches
                .iter()
                .any(|d| d.severity == severity && d.message.contains(needle)),
            "expected {rule_id} ({severity:?}) containing {needle:?}, got: {matches:?}"
        );
    }
}
