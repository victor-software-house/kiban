//! Cargo path, fixture suffix, and `musl` allocator checks.

use std::fs;
use std::path::Path;

use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::fs_path::parent_dir;
use kiban_core::plan::Severity;
use serde::Deserialize;
use toml::Value as TomlValue;

use super::manifest::workspace_manifests;
use super::structure_diag;
use crate::files::{DiscoveredFile, compile_glob_set};

const DEFAULT_PERF_MANIFEST: &str = "bench/Cargo.toml";
const DEFAULT_FIXTURE_GLOBS: &[&str] = &["tests/fixtures/**", "crates/*/tests/fixtures/**"];
const DEFAULT_MUSL_ALLOCATORS: &[&str] = &[
    "mimalloc",
    "tikv-jemallocator",
    "jemallocator",
    "snmalloc-rs",
    "rpmalloc",
];
const VER_CONFIG_CANDIDATES: &[&str] = &[
    ".config/ver.toml",
    ".config/ver.yaml",
    ".config/ver.yml",
    ".ctl/ver.yaml",
];
const CONVENTIONAL_TXT_NAMES: &[&str] = &[
    "CMakeLists.txt",
    "humans.txt",
    "requirements.txt",
    "robots.txt",
    "security.txt",
];

/// Settings for the Linux `musl` allocator check.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct MuslAllocatorOptions {
    pub(super) required: bool,
    pub(super) allowed_crates: Vec<String>,
}

impl Default for MuslAllocatorOptions {
    fn default() -> Self {
        Self {
            required: true,
            allowed_crates: DEFAULT_MUSL_ALLOCATORS
                .iter()
                .map(|c| (*c).to_owned())
                .collect(),
        }
    }
}

/// Settings for the `../` Cargo path check.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct CargoParentPathOptions {
    pub(super) enabled: bool,
    pub(super) perf_manifest: String,
    pub(super) allow_paths: Vec<String>,
}

impl Default for CargoParentPathOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            perf_manifest: DEFAULT_PERF_MANIFEST.to_owned(),
            allow_paths: Vec::new(),
        }
    }
}

/// Settings for fixture and asset suffix checks.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct FixtureSuffixOptions {
    pub(super) enabled: bool,
    pub(super) fixture_globs: Vec<String>,
    pub(super) allowed_asset_suffixes: Vec<String>,
}

impl Default for FixtureSuffixOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            fixture_globs: DEFAULT_FIXTURE_GLOBS
                .iter()
                .map(|g| (*g).to_owned())
                .collect(),
            allowed_asset_suffixes: Vec::new(),
        }
    }
}

/// Flags `../` path deps in workspace `Cargo.toml` files.
pub(super) fn evaluate_cargo_parent_paths(
    repo_root: &Path,
    discovered: &[DiscoveredFile],
    opts: &CargoParentPathOptions,
    fixture_globs: &[String],
    out: &mut Vec<Diagnostic>,
) -> Result<(), KibanError> {
    if !opts.enabled {
        return Ok(());
    }
    let fixtures = compile_glob_set(fixture_globs)?;
    let allow_globs = if opts.allow_paths.is_empty() {
        None
    } else {
        Some(compile_glob_set(&opts.allow_paths)?)
    };
    let excluded_roots = root_workspace_excludes(repo_root);

    for file in discovered {
        let rel = file.display_path.as_str();
        if rel != "Cargo.toml" && !rel.ends_with("/Cargo.toml") {
            continue;
        }
        if rel == opts.perf_manifest
            || rel.split('/').any(|part| part == "fuzz")
            || fixtures.is_match(rel)
            || allow_globs.as_ref().is_some_and(|g| g.is_match(rel))
        {
            continue;
        }
        let Ok(raw) = fs::read_to_string(repo_root.join(rel)) else {
            continue;
        };
        let Ok(doc) = toml::from_str::<TomlValue>(&raw) else {
            continue;
        };
        if is_standalone_workspace(rel, &doc, &excluded_roots) {
            continue;
        }
        out.extend(
            iter_manifest_dep_tables(&doc)
                .into_iter()
                .flat_map(IntoIterator::into_iter)
                .filter_map(|(dep_name, spec)| {
                    let dep_path = spec
                        .as_table()
                        .and_then(|t| t.get("path"))
                        .and_then(TomlValue::as_str)?;
                    has_parent_component(dep_path).then(|| {
                        structure_diag(
                            rel,
                            Severity::Error,
                            format!(
                                "dependency {dep_name:?} climbs with '..' ({dep_path}); inherit from the root Cargo workspace with workspace = true"
                            ),
                            Some(
                                "Join the root workspace or add an explicit allow_paths entry."
                                    .to_owned(),
                            ),
                        )
                    })
                }),
        );
    }
    Ok(())
}

/// Flags `.fixture` and `.txt` files in fixtures and `src/assets/`.
pub(super) fn evaluate_fixture_suffixes(
    discovered: &[DiscoveredFile],
    opts: &FixtureSuffixOptions,
    out: &mut Vec<Diagnostic>,
) -> Result<(), KibanError> {
    if !opts.enabled {
        return Ok(());
    }
    let fixtures = compile_glob_set(&opts.fixture_globs)?;
    for file in discovered {
        let rel = file.display_path.as_str();
        let in_fixture = fixtures.is_match(rel);
        let in_assets = is_asset_path(rel);
        if !in_fixture && !in_assets {
            continue;
        }
        let name = rel.rsplit('/').next().unwrap_or(rel);
        if let Some(real_name) = name.strip_suffix(".fixture") {
            out.push(structure_diag(
                rel,
                Severity::Error,
                format!(
                    "rename to {real_name} (fixture directories already skip linters; do not add a .fixture suffix)"
                ),
                None,
            ));
            continue;
        }
        if let Some(stem) = name.strip_suffix(".txt")
            && !is_legal_notice(name)
            && !CONVENTIONAL_TXT_NAMES.contains(&name)
            && !opts
                .allowed_asset_suffixes
                .iter()
                .any(|s| s.eq_ignore_ascii_case(".txt"))
        {
            let msg = if stem.contains('.') {
                format!(
                    "rename to {stem} (use the real language extension instead of a .txt suffix)"
                )
            } else {
                "replace .txt with a real language or format extension (do not use .txt for fixtures or embedded assets)".to_owned()
            };
            out.push(structure_diag(rel, Severity::Error, msg, None));
            continue;
        }
        if !opts.allowed_asset_suffixes.is_empty()
            && !is_legal_notice(name)
            && !opts
                .allowed_asset_suffixes
                .iter()
                .any(|suffix| name.ends_with(suffix.as_str()))
        {
            out.push(structure_diag(
                rel,
                Severity::Error,
                format!(
                    "test asset {rel:?} does not match allowed_asset_suffixes ({})",
                    opts.allowed_asset_suffixes.join(", ")
                ),
                None,
            ));
        }
    }
    Ok(())
}

/// Checks that `musl` release targets wire a global allocator or opt out.
pub(super) fn evaluate_musl_allocator(
    repo_root: &Path,
    discovered: &[DiscoveredFile],
    opts: &MuslAllocatorOptions,
    out: &mut Vec<Diagnostic>,
) -> Result<(), KibanError> {
    if !opts.required {
        return Ok(());
    }
    let Some(ver_rel) = find_ver_musl_config(repo_root) else {
        return Ok(());
    };

    let mut manifests = workspace_manifests(repo_root, discovered)?;
    if repo_root.join("Cargo.toml").is_file() && !manifests.iter().any(|m| m == "Cargo.toml") {
        manifests.insert(0, "Cargo.toml".to_owned());
    }

    let mut has_allocator_dep = false;
    for manifest_rel in &manifests {
        let Ok(raw) = fs::read_to_string(repo_root.join(manifest_rel)) else {
            continue;
        };
        let Ok(doc) = toml::from_str::<TomlValue>(&raw) else {
            continue;
        };
        if manifest_rel == "Cargo.toml" {
            match check_musl_opt_out(&doc) {
                MuslOptOut::Allowed => return Ok(()),
                MuslOptOut::MissingReason(section) => {
                    out.push(structure_diag(
                        manifest_rel,
                        Severity::Error,
                        format!(
                            "[{section}.metadata.musl-allocator] allow_default = true requires a non-empty reason"
                        ),
                        None,
                    ));
                    return Ok(());
                }
                MuslOptOut::None => {}
            }
        }
        if manifest_has_musl_allocator(&doc, &opts.allowed_crates) {
            has_allocator_dep = true;
        }
    }

    if !has_allocator_dep {
        out.push(structure_diag(
            ver_rel,
            Severity::Error,
            "musl target declared without an allowed musl allocator dependency".to_owned(),
            Some(
                r#"Add mimalloc under [target.'cfg(target_env = "musl")'.dependencies] or opt out with [workspace.metadata.musl-allocator]."#.to_owned(),
            ),
        ));
    }
    if !has_global_allocator_in_sources(repo_root, discovered) {
        out.push(structure_diag(
            ver_rel,
            Severity::Error,
            "musl target declared without #[global_allocator] in any crate source".to_owned(),
            Some(
                r#"Install a global allocator behind #[cfg(target_env = "musl")] or opt out with a reason."#
                    .to_owned(),
            ),
        ));
    }
    Ok(())
}

enum MuslOptOut {
    None,
    Allowed,
    MissingReason(&'static str),
}

fn check_musl_opt_out(doc: &TomlValue) -> MuslOptOut {
    for section in ["workspace", "package"] {
        let Some(opt_out) = doc
            .get(section)
            .and_then(TomlValue::as_table)
            .and_then(|t| t.get("metadata"))
            .and_then(TomlValue::as_table)
            .and_then(|m| m.get("musl-allocator"))
            .and_then(TomlValue::as_table)
        else {
            continue;
        };
        if opt_out.get("allow_default").and_then(TomlValue::as_bool) == Some(true) {
            let has_reason = opt_out
                .get("reason")
                .and_then(TomlValue::as_str)
                .is_some_and(|r| !r.trim().is_empty());
            return if has_reason {
                MuslOptOut::Allowed
            } else {
                MuslOptOut::MissingReason(section)
            };
        }
    }
    MuslOptOut::None
}

fn find_ver_musl_config(repo_root: &Path) -> Option<&'static str> {
    for &candidate in VER_CONFIG_CANDIDATES {
        let full = repo_root.join(candidate);
        let Ok(text) = fs::read_to_string(&full) else {
            continue;
        };
        let has_musl = if Path::new(candidate)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
        {
            toml::from_str::<TomlValue>(&text)
                .ok()
                .and_then(|doc| doc.get("assets").and_then(TomlValue::as_table).cloned())
                .is_some_and(|assets| {
                    assets.iter().any(|(k, v)| {
                        k.to_ascii_lowercase().contains("musl")
                            || v.as_table()
                                .and_then(|t| t.get("triple"))
                                .and_then(TomlValue::as_str)
                                .is_some_and(|tr| tr.to_ascii_lowercase().contains("musl"))
                    })
                })
        } else {
            text.lines().any(|raw| {
                let code = raw.split('#').next().unwrap_or("");
                code.to_ascii_lowercase().contains("musl")
            })
        };
        if has_musl {
            return Some(candidate);
        }
    }
    None
}

fn manifest_has_musl_allocator(doc: &TomlValue, allowed: &[String]) -> bool {
    let mut tables: Vec<&toml::Table> = Vec::new();
    if let Some(deps) = doc.get("dependencies").and_then(TomlValue::as_table) {
        tables.push(deps);
    }
    if let Some(targets) = doc.get("target").and_then(TomlValue::as_table) {
        for (cfg_key, cfg_val) in targets {
            let lower = cfg_key.to_ascii_lowercase();
            let covers_musl = lower.contains("musl")
                || lower.contains(r#"target_os = "linux""#)
                || lower.contains(r#"target_os="linux""#)
                || lower.contains("unix");
            if covers_musl
                && let Some(deps) = cfg_val
                    .as_table()
                    .and_then(|t| t.get("dependencies"))
                    .and_then(TomlValue::as_table)
            {
                tables.push(deps);
            }
        }
    }
    tables.into_iter().any(|table| {
        table.iter().any(|(name, spec)| {
            let pkg_name = spec
                .as_table()
                .and_then(|t| t.get("package"))
                .and_then(TomlValue::as_str)
                .unwrap_or(name.as_str());
            allowed.iter().any(|cand| cand == pkg_name)
        })
    })
}

fn has_global_allocator_in_sources(repo_root: &Path, discovered: &[DiscoveredFile]) -> bool {
    for file in discovered {
        let rel = file.display_path.as_str();
        if !Path::new(rel)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("rs"))
        {
            continue;
        }
        let parts: Vec<&str> = rel.split('/').collect();
        if !parts.contains(&"src")
            || parts
                .iter()
                .any(|p| matches!(*p, "tests" | "examples" | "benches"))
        {
            continue;
        }
        let Ok(text) = fs::read_to_string(repo_root.join(rel)) else {
            continue;
        };
        if text.lines().any(|raw| {
            raw.split("//")
                .next()
                .is_some_and(|code| code.contains("#[global_allocator]"))
        }) {
            return true;
        }
    }
    false
}

fn iter_manifest_dep_tables(doc: &TomlValue) -> Vec<&toml::Table> {
    let mut tables = Vec::new();
    for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(t) = doc.get(key).and_then(TomlValue::as_table) {
            tables.push(t);
        }
    }
    if let Some(ws_deps) = doc
        .get("workspace")
        .and_then(TomlValue::as_table)
        .and_then(|ws| ws.get("dependencies"))
        .and_then(TomlValue::as_table)
    {
        tables.push(ws_deps);
    }
    if let Some(targets) = doc.get("target").and_then(TomlValue::as_table) {
        for cfg_val in targets.values() {
            if let Some(cfg_tbl) = cfg_val.as_table() {
                for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
                    if let Some(t) = cfg_tbl.get(key).and_then(TomlValue::as_table) {
                        tables.push(t);
                    }
                }
            }
        }
    }
    if let Some(patch) = doc.get("patch").and_then(TomlValue::as_table) {
        for source_val in patch.values() {
            if let Some(source_tbl) = source_val.as_table() {
                tables.push(source_tbl);
            }
        }
    }
    tables
}

fn root_workspace_excludes(repo_root: &Path) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(repo_root.join("Cargo.toml")) else {
        return Vec::new();
    };
    let Ok(doc) = toml::from_str::<TomlValue>(&raw) else {
        return Vec::new();
    };
    doc.get("workspace")
        .and_then(TomlValue::as_table)
        .and_then(|ws| ws.get("exclude"))
        .and_then(TomlValue::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(TomlValue::as_str)
                .map(|s| s.trim_start_matches("./").trim_matches('/').to_owned())
                .filter(|s| !s.is_empty())
                .collect()
        })
}

fn is_standalone_workspace(rel: &str, doc: &TomlValue, excluded_roots: &[String]) -> bool {
    if doc.get("workspace").and_then(TomlValue::as_table).is_none() {
        return false;
    }
    let dir = parent_dir(rel);
    excluded_roots
        .iter()
        .any(|ex| dir == ex || dir.starts_with(&format!("{ex}/")))
}

fn has_parent_component(raw: &str) -> bool {
    raw.replace('\\', "/").split('/').any(|seg| seg == "..")
}

fn is_asset_path(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    parts.windows(2).any(|w| w == ["src", "assets"])
}

fn is_legal_notice(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    ["LICENSE", "LICENCE", "NOTICE", "COPYING"]
        .iter()
        .any(|prefix| upper.starts_with(prefix))
}
