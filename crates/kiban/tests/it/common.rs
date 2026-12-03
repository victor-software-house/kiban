use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};
use std::{fs, io};

use kiban::core::cache::CacheMode;
use kiban::core::diagnostic::Diagnostic;
use kiban::core::error::KibanError;
use kiban::core::pack::BuiltinPackSource;
use kiban::core::plan::{Plan, Severity};
use kiban::engine::checks::Selector;
use kiban::engine::engine::{CheckOptions, CheckReport, run_check};
use kiban::engine::files::FileScope;
use kiban::luau::sandbox::evaluate_plan;
use tempfile::{Builder, TempDir};

pub(crate) fn fixture_dir(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(rel)
}

pub(crate) fn check_dir(dir: &Path) -> Result<CheckReport, KibanError> {
    check_dir_with_selectors(dir, &[])
}

pub(crate) fn check_dir_with_selectors(
    dir: &Path,
    selectors: &[&str],
) -> Result<CheckReport, KibanError> {
    let plan = if dir.join("kiban.luau").is_file() || dir.join(".kiban").is_dir() {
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
            selectors: selectors.iter().map(|s| Selector::parse(s)).collect(),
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

pub(crate) struct Suite {
    dir: TempDir,
}

impl Suite {
    pub(crate) fn new(name: &str) -> io::Result<Self> {
        let dir = Builder::new().prefix(&format!("kiban-{name}-")).tempdir()?;
        Ok(Self { dir })
    }

    pub(crate) fn scenario(&self, label: &str) -> io::Result<Scenario> {
        let base = Builder::new()
            .prefix(&format!("{label}-"))
            .tempdir_in(self.dir.path())?;
        let repo = base.path().join("repo");
        let cache = base.path().join("cache");
        fs::create_dir_all(&repo)?;
        fs::create_dir_all(&cache)?;
        Ok(Scenario {
            _base: base,
            repo,
            cache,
        })
    }
}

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
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} must stay inside the scenario root", rel.display()),
            ));
        }
        Ok(self.repo.join(rel))
    }
}

fn copy_tree(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}
