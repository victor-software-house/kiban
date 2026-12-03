use std::fmt::Write as _;
use std::fs;
use std::path::{Component, Path, PathBuf};

use kiban::core::cache::CacheMode;
use kiban::core::diagnostic::Diagnostic;
use kiban::core::pack::BuiltinPackSource;
use kiban::core::plan::Severity;
use kiban::engine::engine::{CheckOptions, CheckReport, run_check};
use kiban::engine::files::FileScope;
use kiban::luau::sandbox::evaluate_plan;
use tempfile::{Builder, TempDir};

/// Resolves a fixture directory under `crates/kiban/tests/fixtures/`.
pub(crate) fn fixture_dir(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(rel)
}

/// Evaluates `.kiban/` and runs an uncached check across all files in `dir`.
pub(crate) fn check_dir(dir: &Path) -> CheckReport {
    let plan = evaluate_plan(dir, &BuiltinPackSource)
        .unwrap_or_else(|err| panic!("plan failed for {}: {err}", dir.display()));
    run_check(
        dir,
        &plan,
        &CheckOptions {
            scope: FileScope::All,
            cache_mode: CacheMode::Disabled,
            cache_file: None,
        },
    )
    .unwrap_or_else(|err| panic!("check failed for {}: {err}", dir.display()))
}

/// Renders diagnostics as stable, human-readable lines for `insta` snapshots.
pub(crate) fn render_diagnostics(diagnostics: &[Diagnostic]) -> String {
    let mut out = String::new();
    for diag in diagnostics {
        let level = match diag.severity {
            Severity::Error => "error",
            Severity::Warn => "warn",
            Severity::Info => "info",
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

/// Temporary directory root for one test suite; removed on drop.
pub(crate) struct Suite {
    name: String,
    dir: TempDir,
}

impl Suite {
    #[track_caller]
    pub(crate) fn new(name: &str) -> Self {
        let dir = Builder::new()
            .prefix(&format!("kiban-{name}-"))
            .tempdir()
            .unwrap_or_else(|err| panic!("create temp suite {name}: {err}"));
        Self {
            name: name.to_owned(),
            dir,
        }
    }

    #[track_caller]
    pub(crate) fn scenario(&self, label: &str) -> Scenario {
        let base = Builder::new()
            .prefix(&format!("{label}-"))
            .tempdir_in(self.dir.path())
            .unwrap_or_else(|err| panic!("create {} scenario {label}: {err}", self.name));
        let repo = base.path().join("repo");
        let cache = base.path().join("cache");
        fs::create_dir_all(&repo).unwrap_or_else(|err| panic!("create {}: {err}", repo.display()));
        fs::create_dir_all(&cache)
            .unwrap_or_else(|err| panic!("create {}: {err}", cache.display()));
        Scenario {
            _base: base,
            repo,
            cache,
        }
    }
}

/// Isolated mutable repository directory with a sibling cache path.
pub(crate) struct Scenario {
    _base: TempDir,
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

    #[track_caller]
    pub(crate) fn file(&self, rel: impl AsRef<Path>, body: impl AsRef<[u8]>) -> PathBuf {
        let target = self.confined(rel.as_ref());
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .unwrap_or_else(|err| panic!("create {}: {err}", parent.display()));
        }
        fs::write(&target, body).unwrap_or_else(|err| panic!("write {}: {err}", target.display()));
        target
    }

    #[track_caller]
    pub(crate) fn copy_fixture_dir(&self, fixture_rel: &str) {
        let src = fixture_dir(fixture_rel);
        copy_tree(&src, &self.repo);
    }

    #[track_caller]
    pub(crate) fn read(&self, rel: impl AsRef<Path>) -> String {
        let target = self.confined(rel.as_ref());
        fs::read_to_string(&target).unwrap_or_else(|err| panic!("read {}: {err}", target.display()))
    }

    #[track_caller]
    fn confined(&self, rel: &Path) -> PathBuf {
        assert!(
            rel.components()
                .all(|part| matches!(part, Component::Normal(_) | Component::CurDir)),
            "{} must stay inside the scenario root",
            rel.display()
        );
        self.repo.join(rel)
    }
}

#[track_caller]
fn copy_tree(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap_or_else(|err| panic!("create {}: {err}", dst.display()));
    let entries = fs::read_dir(src).unwrap_or_else(|err| panic!("read {}: {err}", src.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|err| panic!("entry in {}: {err}", src.display()));
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_tree(&from, &to);
        } else {
            fs::copy(&from, &to)
                .unwrap_or_else(|err| panic!("copy {} to {}: {err}", from.display(), to.display()));
        }
    }
}
