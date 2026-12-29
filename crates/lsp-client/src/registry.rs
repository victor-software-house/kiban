//! TOML server list, `!id`/`...` overrides, and binary lookup.

#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

use bok::Defaults;
use kiban_core::trust::TrustLevel;
use serde::Deserialize;

use crate::config::{
    DEFAULT_REQUEST_TIMEOUT_MS, DEFAULT_STARTUP_TIMEOUT_MS, LspBridgeConfig, ServerOverlay,
    ServerSpec,
};

/// Resolved executable location and how it was discovered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedBinary {
    /// Executable path ready for spawning.
    pub path: PathBuf,
    /// Discovery stage that located this binary.
    pub source: BinaryOrigin,
}

/// Stage that located a server binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOrigin {
    /// Explicit `binary.path` declared in `.kiban/init.luau`.
    ExplicitPath,
    /// Toolchain lookup (for example `rustup which`) or `node_modules/.bin`.
    ToolchainOrLocal,
    /// System `PATH` lookup verified with a liveness probe.
    SystemPath,
}

/// Compile-time validated built-in server entry loaded from
/// `builtin_servers.toml`.
#[derive(Debug, Clone)]
struct BuiltinServerDefaults {
    languages: Vec<String>,
    cmd: String,
    args: Vec<String>,
    root_markers: Vec<String>,
}

impl From<BuiltinServerDefaults> for ServerOverlay {
    fn from(
        BuiltinServerDefaults {
            languages,
            cmd,
            args,
            root_markers,
        }: BuiltinServerDefaults,
    ) -> Self {
        Self {
            languages: Some(languages),
            cmd: Some(cmd),
            args: Some(args),
            root_markers: Some(root_markers),
            ..Self::default()
        }
    }
}

/// Compile-time validated built-in server registry loaded from
/// `builtin_servers.toml`.
#[derive(Debug, Clone, Defaults)]
#[bok(defaults(file = "src/builtin_servers.toml"))]
struct BuiltinRegistryDefaults {
    languages: BTreeMap<String, Vec<String>>,
    #[bok(inline)]
    servers: BTreeMap<String, BuiltinServerDefaults>,
}

/// TOML file loaded from `builtin_servers.toml` or a user `registry_file`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RegistryFile {
    /// Default server IDs per language key.
    pub languages: BTreeMap<String, Vec<String>>,
    /// Typed server overlays keyed by server ID.
    pub servers: BTreeMap<String, ServerOverlay>,
}

fn builtin_registry() -> &'static RegistryFile {
    static CACHE: OnceLock<RegistryFile> = OnceLock::new();
    CACHE.get_or_init(|| {
        let BuiltinRegistryDefaults { languages, servers } = BuiltinRegistryDefaults::default();
        RegistryFile {
            languages,
            servers: servers
                .into_iter()
                .map(|(id, entry)| (id, ServerOverlay::from(entry)))
                .collect(),
        }
    })
}

/// Returns the built-in server specifications parsed from
/// `builtin_servers.toml`, indexed by server ID.
#[must_use]
pub fn builtin_servers() -> BTreeMap<String, ServerSpec> {
    builtin_registry()
        .servers
        .iter()
        .map(|(id, overlay)| {
            (
                id.clone(),
                ServerSpec::from_overlays(
                    id,
                    [overlay.clone()],
                    DEFAULT_STARTUP_TIMEOUT_MS,
                    DEFAULT_REQUEST_TIMEOUT_MS,
                ),
            )
        })
        .collect()
}

/// Returns default ordered server IDs for a canonical language key from
/// `builtin_servers.toml`.
#[must_use]
pub fn default_server_ids_for_language(lang: &str) -> Vec<String> {
    builtin_registry()
        .languages
        .get(&lang.to_ascii_lowercase())
        .cloned()
        .unwrap_or_default()
}

/// Applies `!id` negation and `...` default expansion algebra to `defaults`.
#[must_use]
pub fn resolve_language_server_ids(
    defaults: &[String],
    overrides: Option<&[String]>,
) -> Vec<String> {
    let Some(entries) = overrides else {
        return defaults.to_vec();
    };

    let mut disabled = BTreeSet::new();
    let mut explicit_named = BTreeSet::new();
    for entry in entries {
        match entry.strip_prefix('!') {
            Some(neg) => {
                disabled.insert(neg);
            }
            None if entry != "..." => {
                explicit_named.insert(entry.as_str());
            }
            None => {}
        }
    }

    let only_negations = !entries.is_empty() && entries.iter().all(|s| s.starts_with('!'));
    let mut resolved = Vec::new();
    let mut seen = BTreeSet::new();

    if only_negations {
        for def in defaults {
            if !disabled.contains(def.as_str()) && seen.insert(def.clone()) {
                resolved.push(def.clone());
            }
        }
    } else {
        for entry in entries {
            match entry.as_str() {
                s if s.starts_with('!') => {}
                "..." => {
                    for def in defaults {
                        if !disabled.contains(def.as_str())
                            && !explicit_named.contains(def.as_str())
                            && seen.insert(def.clone())
                        {
                            resolved.push(def.clone());
                        }
                    }
                }
                id => {
                    if !disabled.contains(id) && seen.insert(id.to_owned()) {
                        resolved.push(id.to_owned());
                    }
                }
            }
        }
    }
    resolved
}

/// Builds merged [`ServerSpec`] entries for `lang` from built-in TOML,
/// `registry_file`, and `.kiban/init.luau`.
#[must_use]
pub fn resolve_servers_for_language(
    lang: &str,
    config: &LspBridgeConfig,
    repo_root: &Path,
) -> Vec<ServerSpec> {
    let key = lang.to_ascii_lowercase();
    let mut reg = builtin_registry().clone();

    if let Some(raw_path) = &config.registry_file {
        let path = resolve_explicit_path(raw_path, repo_root);
        if let Ok(text) = fs::read_to_string(&path)
            && let Ok(external) = toml::from_str::<RegistryFile>(&text)
        {
            for (lang_key, ids) in external.languages {
                reg.languages.insert(lang_key.to_ascii_lowercase(), ids);
            }
            for (id, overlay) in external.servers {
                let merged = match reg.servers.remove(&id) {
                    Some(prev) => prev.compose(overlay),
                    None => overlay,
                };
                reg.servers.insert(id, merged);
            }
        }
    }

    let mut defaults = reg.languages.get(&key).cloned().unwrap_or_default();

    for (id, overlay) in &config.servers {
        let declares_lang = overlay
            .languages
            .as_ref()
            .is_some_and(|langs| langs.iter().any(|l| l.eq_ignore_ascii_case(&key)));
        if declares_lang && !defaults.contains(id) {
            defaults.push(id.clone());
        }
    }

    let overrides = config.language_servers.get(&key).map(Vec::as_slice);
    let ordered_ids = resolve_language_server_ids(&defaults, overrides);

    ordered_ids
        .into_iter()
        .filter_map(|id| {
            let layers: Vec<ServerOverlay> = [reg.servers.get(&id), config.servers.get(&id)]
                .into_iter()
                .flatten()
                .cloned()
                .collect();
            (!layers.is_empty()).then(|| {
                ServerSpec::from_overlays(
                    &id,
                    layers,
                    config.startup_timeout_ms,
                    config.request_timeout_ms,
                )
            })
        })
        .collect()
}

/// Finds a binary for `spec` in strict order and never downloads tools:
/// 1. Explicit `binary.path` (trusted workspaces only).
/// 2. Toolchain (`rustup which`) or `node_modules/.bin` (trusted only for
///    local).
/// 3. System `PATH` verified with a quick `--help`/`--version` probe.
#[must_use]
pub fn discover_server_binary(spec: &ServerSpec, repo_root: &Path) -> Option<ResolvedBinary> {
    discover_server_binary_with_trust(spec, repo_root, TrustLevel::Trusted)
}

/// Like [`discover_server_binary`], skipping repo-local paths (`binary.path`
/// and `node_modules/.bin`) when `trust_level` is not [`TrustLevel::Trusted`].
#[must_use]
pub fn discover_server_binary_with_trust(
    spec: &ServerSpec,
    repo_root: &Path,
    trust_level: TrustLevel,
) -> Option<ResolvedBinary> {
    let timeout = Duration::from_millis(spec.probe_timeout_ms);
    let allow_repo_local = LspBridgeConfig::can_use_repo_local_overrides(trust_level);

    if allow_repo_local && let Some(explicit) = spec.explicit_binary_path() {
        let candidate = resolve_explicit_path(explicit, repo_root);
        return (is_executable_file(&candidate) && probe_binary(&candidate, timeout)).then_some(
            ResolvedBinary {
                path: candidate,
                source: BinaryOrigin::ExplicitPath,
            },
        );
    }

    lookup_toolchain_or_local(spec, repo_root, trust_level)
        .filter(|local| is_executable_file(local) && probe_binary(local, timeout))
        .map(|path| ResolvedBinary {
            path,
            source: BinaryOrigin::ToolchainOrLocal,
        })
        .or_else(|| {
            let path_env = env::var_os("PATH")?;
            env::split_paths(&path_env)
                .map(|dir| dir.join(&spec.cmd))
                .find(|candidate| is_executable_file(candidate) && probe_binary(candidate, timeout))
                .map(|path| ResolvedBinary {
                    path,
                    source: BinaryOrigin::SystemPath,
                })
        })
}

fn resolve_explicit_path(raw: &str, repo_root: &Path) -> PathBuf {
    let path = PathBuf::from(raw);
    if path.is_absolute() { path } else { repo_root.join(path) }
}

fn lookup_toolchain_or_local(
    spec: &ServerSpec,
    repo_root: &Path,
    trust_level: TrustLevel,
) -> Option<PathBuf> {
    if spec.id == "rust-analyzer"
        && let Ok(out) = Command::new("rustup")
            .args(["which", "rust-analyzer"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if !text.is_empty() {
            return Some(PathBuf::from(text));
        }
    }

    if !LspBridgeConfig::can_use_repo_local_overrides(trust_level) {
        return None;
    }
    let local_bin = repo_root.join("node_modules").join(".bin").join(&spec.cmd);
    local_bin.is_file().then_some(local_bin)
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;

    path.metadata()
        .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111) != 0)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

/// Runs a quick `--version` or `--help` liveness probe to reject broken shims.
#[must_use]
pub fn probe_binary(path: &Path, timeout: Duration) -> bool {
    ["--version", "--help"]
        .into_iter()
        .any(|flag| run_bounded_probe(path, flag, timeout))
}

fn run_bounded_probe(path: &Path, flag: &str, timeout: Duration) -> bool {
    let Ok(mut child) = Command::new(path)
        .arg(flag)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}
