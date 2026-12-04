//! Tier 3 external `--config` tool adapters shared by CLI and `kiban lsp`.

mod config;
mod run;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use globset::{Glob, GlobSet, GlobSetBuilder};
use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::plan::Plan;
use kiban_core::trust::TrustLevel;
use rayon::prelude::{IntoParallelRefIterator, ParallelIterator};

pub use self::config::{default_cfg_cache_dir, materialize_adapter_config};
use self::config::{shfmt_args, typos_excludes};
use self::run::{
    format_nixfmt, format_rumdl, format_shfmt, format_stylua, run_hakkiri, run_jactionlint,
    run_nixfmt_check, run_rumdl_check, run_shellcheck, run_shfmt_check, run_stylua_check,
    run_typos,
};
use crate::checks::{Selector, is_disabled, lookup_override, normalize_id};
use crate::files::DiscoveredFile;

/// Repo-root configs owned by upstream LSPs without `--config`.
///
/// `kiban` leaves these files as-is at the repo root and writes no shadow
/// cache copy for them.
pub const FIXED_ROOT_CONFIGS: &[&str] = &[
    "tombi.toml",
    "Cargo.toml",
    "rust-toolchain.toml",
    "rustfmt.toml",
    "clippy.toml",
    "deny.toml",
    "oxlint.config.ts",
    "tsconfig.json",
    ".golangci.yml",
    ".swift-format",
];

/// Supported Tier 3 external tool adapters invoked with hashed `--config`
/// files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AdapterId {
    /// Spelling checker (`typos`).
    Typos,
    /// Markdown linter and formatter (`rumdl`).
    Rumdl,
    /// Prose style linter (`hakkiri`).
    Hakkiri,
    /// Shell script linter (`shellcheck`).
    Shellcheck,
    /// Shell script formatter (`shfmt`).
    Shfmt,
    /// GitHub Actions workflow linter (`jactionlint`).
    Jactionlint,
    /// Luau formatter (`stylua`).
    Stylua,
    /// Nix formatter (`nixfmt`).
    Nixfmt,
}

impl AdapterId {
    /// All supported built-in Tier 3 adapters in deterministic order.
    pub const ALL: &[Self] = &[
        Self::Typos,
        Self::Rumdl,
        Self::Hakkiri,
        Self::Shellcheck,
        Self::Shfmt,
        Self::Jactionlint,
        Self::Stylua,
        Self::Nixfmt,
    ];

    /// Parses an adapter name from a `tool`, `configure`, or CLI selector ID.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = normalize_id(raw);
        let head = normalized.split('/').next().unwrap_or(&normalized);
        match head {
            "typos" => Some(Self::Typos),
            "rumdl" => Some(Self::Rumdl),
            "hakkiri" => Some(Self::Hakkiri),
            "shellcheck" => Some(Self::Shellcheck),
            "shfmt" => Some(Self::Shfmt),
            "jactionlint" => Some(Self::Jactionlint),
            "stylua" => Some(Self::Stylua),
            "nixfmt" => Some(Self::Nixfmt),
            _ => None,
        }
    }

    /// Canonical adapter ID string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Typos => "typos",
            Self::Rumdl => "rumdl",
            Self::Hakkiri => "hakkiri",
            Self::Shellcheck => "shellcheck",
            Self::Shfmt => "shfmt",
            Self::Jactionlint => "jactionlint",
            Self::Stylua => "stylua",
            Self::Nixfmt => "nixfmt",
        }
    }

    /// Default executable binary name on `PATH`.
    #[must_use]
    pub const fn default_bin(self) -> &'static str {
        self.as_str()
    }

    /// Default repository-relative file globs handled by this adapter.
    #[must_use]
    pub const fn default_globs(self) -> &'static [&'static str] {
        match self {
            Self::Typos => &["**/*"],
            Self::Rumdl => &["**/*.md", "**/*.markdown"],
            Self::Hakkiri => &["**/*.md", "**/*.rs"],
            Self::Shellcheck | Self::Shfmt => &["**/*.sh", "**/*.bash"],
            Self::Jactionlint => &[
                ".github/workflows/*.yml",
                ".github/workflows/*.yaml",
                "action.yml",
                "action.yaml",
                "**/action.yml",
                "**/action.yaml",
            ],
            Self::Stylua => &["**/*.luau", "**/*.lua"],
            Self::Nixfmt => &["**/*.nix"],
        }
    }

    /// True if this adapter formats source buffers for `kiban fix` and LSP.
    #[must_use]
    pub const fn is_formatter(self) -> bool {
        matches!(
            self,
            Self::Rumdl | Self::Shfmt | Self::Stylua | Self::Nixfmt
        )
    }
}

/// Returns true if `name` refers to a fixed repo-root config or upstream LSP
/// tool (`tombi`) that `kiban` must never shadow in its config cache.
#[must_use]
pub fn is_fixed_root_config(name: &str) -> bool {
    let normalized = normalize_id(name);
    let head = normalized.split('/').next().unwrap_or(&normalized);
    if head.eq_ignore_ascii_case("tombi")
        || head.eq_ignore_ascii_case("rustfmt")
        || head.eq_ignore_ascii_case("clippy")
        || head.eq_ignore_ascii_case("cargo-deny")
        || head.eq_ignore_ascii_case("oxlint")
        || head.eq_ignore_ascii_case("golangci-lint")
        || head.eq_ignore_ascii_case("swift-format")
    {
        return true;
    }
    FIXED_ROOT_CONFIGS.contains(&name)
}

/// One resolved Tier 3 adapter ready to run over buffers or files.
#[derive(Debug, Clone)]
pub struct ResolvedAdapter {
    /// Built-in adapter identity.
    pub id: AdapterId,
    /// Binary path or name to execute.
    pub bin: String,
    /// File globs matched against repo-relative POSIX paths.
    pub globs: Vec<String>,
    /// Materialized hashed config file under `${XDG_CACHE_HOME}/kiban/cfg/`.
    pub config_path: Option<PathBuf>,
    matcher: GlobSet,
    typos_excludes: Option<GlobSet>,
}

impl ResolvedAdapter {
    fn matches_path(&self, rel_path: &str, source: &str) -> bool {
        if self.matcher.is_match(rel_path) {
            return true;
        }
        matches!(self.id, AdapterId::Shellcheck | AdapterId::Shfmt)
            && !rel_path.contains('.')
            && has_shell_shebang(source)
    }

    fn is_typos_excluded(&self, rel_path: &str) -> bool {
        self.typos_excludes
            .as_ref()
            .is_some_and(|set| set.is_match(rel_path))
    }
}

/// Resolves active Tier 3 adapters and writes their hashed `--config` files.
///
/// # Errors
///
/// Returns [`KibanError`] if a config file cannot be rendered or written.
pub fn resolve_active_adapters(
    plan: &Plan,
    selectors: &[Selector],
    trust_level: TrustLevel,
    cache_dir: Option<&Path>,
) -> Result<Vec<ResolvedAdapter>, KibanError> {
    let mut ids = BTreeSet::new();

    for spec in &plan.tools {
        if is_fixed_root_config(&spec.id) {
            continue;
        }
        if let Some(id) = AdapterId::parse(&spec.id) {
            ids.insert(id);
        }
    }
    for key in plan.overrides.keys() {
        if is_fixed_root_config(key) {
            continue;
        }
        if let Some(id) = AdapterId::parse(key) {
            ids.insert(id);
        }
    }
    for sel in selectors {
        if is_fixed_root_config(sel.as_str()) {
            continue;
        }
        if let Some(id) = AdapterId::parse(sel.as_str()) {
            ids.insert(id);
        }
    }

    let mut out = Vec::new();
    for id in ids {
        if is_disabled(plan, id.as_str()) {
            continue;
        }
        if !selectors.is_empty()
            && !selectors
                .iter()
                .any(|sel| sel.matches_namespace(id.as_str()))
        {
            continue;
        }
        let tool_spec = plan
            .tools
            .iter()
            .find(|spec| AdapterId::parse(&spec.id) == Some(id));
        let bin = resolve_adapter_bin(id, tool_spec.map(|s| s.bin.as_str()), trust_level);
        let globs = tool_spec.filter(|spec| !spec.globs.is_empty()).map_or_else(
            || {
                id.default_globs()
                    .iter()
                    .map(|pat| (*pat).to_owned())
                    .collect()
            },
            |spec| spec.globs.clone(),
        );
        let matcher = compile_glob_set(&globs, "adapter glob")?;
        let typos_excludes = if id == AdapterId::Typos {
            let excludes = typos_excludes(plan);
            if excludes.is_empty() {
                None
            } else {
                Some(compile_glob_set(&excludes, "typos exclude")?)
            }
        } else {
            None
        };
        let config_path = materialize_adapter_config(id, plan, cache_dir)?;
        out.push(ResolvedAdapter {
            id,
            bin,
            globs,
            config_path,
            matcher,
            typos_excludes,
        });
    }
    Ok(out)
}

/// Runs active Tier 3 adapters against one in-memory buffer.
///
/// # Errors
///
/// Returns [`KibanError`] if adapter globs or config rendering fails.
pub fn run_adapters_on_buffer(
    repo_root: &Path,
    plan: &Plan,
    rel_path: &str,
    source: &str,
    selectors: &[Selector],
    trust_level: TrustLevel,
    cache_dir: Option<&Path>,
) -> Result<Vec<Diagnostic>, KibanError> {
    let adapters = resolve_active_adapters(plan, selectors, trust_level, cache_dir)?;
    Ok(run_resolved_on_buffer(
        repo_root, plan, &adapters, selectors, rel_path, source,
    ))
}

/// Runs active Tier 3 adapters across all discovered files in parallel.
///
/// # Errors
///
/// Returns [`KibanError`] if adapter setup or file reads fail.
pub fn run_adapters_on_files(
    repo_root: &Path,
    plan: &Plan,
    discovered: &[DiscoveredFile],
    selectors: &[Selector],
    trust_level: TrustLevel,
    cache_dir: Option<&Path>,
) -> Result<Vec<Diagnostic>, KibanError> {
    let adapters = resolve_active_adapters(plan, selectors, trust_level, cache_dir)?;
    if adapters.is_empty() {
        return Ok(Vec::new());
    }

    let per_file: Vec<Vec<Diagnostic>> = discovered
        .par_iter()
        .map(|file| {
            let Ok(source) = fs::read_to_string(&file.path) else {
                return Vec::new();
            };
            run_resolved_on_buffer(
                repo_root,
                plan,
                &adapters,
                selectors,
                &file.display_path,
                &source,
            )
        })
        .collect();

    let mut out = Vec::new();
    for diags in per_file {
        out.extend(diags);
    }
    Ok(out)
}

/// Formats one buffer with all active Tier 3 formatters.
///
/// Returns `Ok(Some(text))` when formatting changed the buffer, or `Ok(None)`
/// when unchanged or no formatter applies.
///
/// # Errors
///
/// Returns [`KibanError`] if adapter config rendering fails.
pub fn format_with_adapters(
    repo_root: &Path,
    plan: &Plan,
    rel_path: &str,
    source: &str,
    trust_level: TrustLevel,
    cache_dir: Option<&Path>,
) -> Result<Option<String>, KibanError> {
    let adapters = resolve_active_adapters(plan, &[], trust_level, cache_dir)?;
    Ok(format_with_resolved_adapters(
        repo_root, plan, &adapters, rel_path, source,
    ))
}

/// Formats one buffer using pre-resolved Tier 3 adapters.
///
/// Returns `Some(text)` when formatting changed the buffer, or `None` when
/// unchanged or no formatter applies.
#[must_use]
pub fn format_with_resolved_adapters(
    repo_root: &Path,
    plan: &Plan,
    adapters: &[ResolvedAdapter],
    rel_path: &str,
    source: &str,
) -> Option<String> {
    let mut current = source.to_owned();
    let mut changed = false;

    for adapter in adapters {
        if !adapter.id.is_formatter() || !adapter.matches_path(rel_path, &current) {
            continue;
        }
        let formatted = match adapter.id {
            AdapterId::Rumdl => format_rumdl(
                repo_root,
                &adapter.bin,
                adapter.config_path.as_deref(),
                &current,
            ),
            AdapterId::Shfmt => {
                let extra = shfmt_args(plan);
                format_shfmt(repo_root, &adapter.bin, rel_path, &extra, &current)
            }
            AdapterId::Stylua => format_stylua(
                repo_root,
                &adapter.bin,
                adapter.config_path.as_deref(),
                rel_path,
                &current,
            ),
            AdapterId::Nixfmt => format_nixfmt(repo_root, &adapter.bin, rel_path, &current),
            AdapterId::Typos
            | AdapterId::Hakkiri
            | AdapterId::Shellcheck
            | AdapterId::Jactionlint => None,
        };
        if let Some(next) = formatted
            && next != current
        {
            current = next;
            changed = true;
        }
    }

    changed.then_some(current)
}

fn run_resolved_on_buffer(
    repo_root: &Path,
    plan: &Plan,
    adapters: &[ResolvedAdapter],
    selectors: &[Selector],
    rel_path: &str,
    source: &str,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for adapter in adapters {
        if !adapter.matches_path(rel_path, source) {
            continue;
        }
        if adapter.id == AdapterId::Typos && adapter.is_typos_excluded(rel_path) {
            continue;
        }
        let diags = match adapter.id {
            AdapterId::Typos => run_typos(
                repo_root,
                &adapter.bin,
                adapter.config_path.as_deref(),
                rel_path,
                source,
            ),
            AdapterId::Rumdl => run_rumdl_check(
                repo_root,
                &adapter.bin,
                adapter.config_path.as_deref(),
                rel_path,
                source,
            ),
            AdapterId::Hakkiri => run_hakkiri(
                &adapter.bin,
                adapter.config_path.as_deref(),
                rel_path,
                source,
            ),
            AdapterId::Shellcheck => run_shellcheck(
                repo_root,
                &adapter.bin,
                adapter.config_path.as_deref(),
                rel_path,
                source,
            ),
            AdapterId::Shfmt => {
                let extra = shfmt_args(plan);
                run_shfmt_check(repo_root, &adapter.bin, rel_path, &extra, source)
            }
            AdapterId::Jactionlint => run_jactionlint(
                repo_root,
                &adapter.bin,
                adapter.config_path.as_deref(),
                rel_path,
                source,
            ),
            AdapterId::Stylua => run_stylua_check(
                repo_root,
                &adapter.bin,
                adapter.config_path.as_deref(),
                rel_path,
                source,
            ),
            AdapterId::Nixfmt => run_nixfmt_check(repo_root, &adapter.bin, rel_path, source),
        };
        out.extend(
            diags
                .into_iter()
                .filter(|diag| adapter_diag_selected(plan, selectors, adapter.id, &diag.rule_id)),
        );
    }
    out
}

fn adapter_diag_selected(
    plan: &Plan,
    selectors: &[Selector],
    adapter_id: AdapterId,
    rule_id: &str,
) -> bool {
    if is_disabled(plan, rule_id) || is_disabled(plan, adapter_id.as_str()) {
        return false;
    }
    if selectors.is_empty() {
        return true;
    }
    selectors
        .iter()
        .any(|sel| sel.matches_id(rule_id) || normalize_id(sel.as_str()) == adapter_id.as_str())
}

fn compile_glob_set(patterns: &[String], label: &str) -> Result<GlobSet, KibanError> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        let glob = Glob::new(pattern)
            .map_err(|err| KibanError::Plan(format!("invalid {label} {pattern:?}: {err}")))?;
        builder.add(glob);
    }
    builder
        .build()
        .map_err(|err| KibanError::Plan(format!("failed to compile {label}s: {err}")))
}

fn resolve_adapter_bin(id: AdapterId, configured: Option<&str>, trust_level: TrustLevel) -> String {
    let Some(custom) = configured else {
        return id.default_bin().to_owned();
    };
    if trust_level == TrustLevel::Untrusted && custom != id.default_bin() {
        return id.default_bin().to_owned();
    }
    custom.to_owned()
}

fn has_shell_shebang(source: &str) -> bool {
    let first = source.lines().next().unwrap_or("");
    first.starts_with("#!")
        && (first.contains("/sh") || first.contains("bash") || first.contains(" sh"))
}

pub(super) fn has_explicit_override(plan: &Plan, id: AdapterId) -> bool {
    lookup_override(plan, id.as_str()).is_some()
}
