//! Rule pack lookup trait, built-in `@std` lists, and disk pack search.

#[rustfmt::skip]
mod generated;
#[cfg(test)]
mod tests;

use std::{
    borrow::Cow,
    collections::BTreeMap,
    env,
    ffi::OsStr,
    fmt::Debug,
    fs,
    path::{Path, PathBuf},
};

pub use self::generated::{
    BUILTIN_PACKS, CODE_PACKS, LUAU_PACKS, MISE_PACKS, NIX_PACKS, OPENSPEC_PACKS, RUST_PACKS,
    SHELL_PACKS, STRICT_PACKS, SWIFT_PACKS,
};

/// Env var naming colon-separated external pack roots (set by `pm env`).
pub const KIBAN_PACKS_DIR_ENV: &str = "KIBAN_PACKS_DIR";

/// Env var overriding `pm`'s state directory (`$XDG_STATE_HOME/pm` by default).
pub const PM_STATE_DIR_ENV: &str = "PM_STATE_DIR";

/// Env inputs that locate `pm`'s state root for a repo's `pm.toml`.
#[derive(Debug, Default, Clone, Copy)]
pub struct PmEnv<'a> {
    /// Explicit `$PM_STATE_DIR` override.
    pub pm_state_dir: Option<&'a OsStr>,
    /// `$XDG_STATE_HOME` fallback base.
    pub xdg_state_home: Option<&'a OsStr>,
    /// `$HOME` fallback base (`$HOME/.local/state/pm`).
    pub home: Option<&'a OsStr>,
}

/// On-disk Luau rule pack loaded from `.kiban/packs`, `.pm/kiban`, a `pm`
/// state env root, `$KIBAN_PACKS_DIR`, or `share/kiban`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalPack {
    /// Pack name, such as `@acme/rust` or `@verctl`.
    pub name: String,
    /// Pack root dir that contains `init.luau`.
    pub root: PathBuf,
    /// Pack entry file (`<root>/init.luau`).
    pub entry: PathBuf,
    /// Optional Luau types file (`<root>/types.d.luau`).
    pub luau_defs: Option<PathBuf>,
}

/// Read-only lookup for built-in `@std` or on-disk rule packs.
pub trait PackSource: Debug + Send + Sync {
    /// Returns true when `@<namespace>/<pack>` or `@<pack>` exists.
    fn has_pack(&self, pack_ref: &str) -> bool;

    /// Returns optional Luau types text bundled with `pack_ref`.
    fn luau_defs(&self, _pack_ref: &str) -> Option<Cow<'_, str>> {
        None
    }

    /// Returns on-disk pack paths when `pack_ref` is an external pack.
    fn external_pack(&self, _pack_ref: &str) -> Option<&ExternalPack> {
        None
    }
}

/// Built-in `@std` pack source compiled into `kiban`.
#[derive(Debug, Default, Clone, Copy)]
pub struct BuiltinPackSource;

impl PackSource for BuiltinPackSource {
    fn has_pack(&self, pack_ref: &str) -> bool {
        BUILTIN_PACKS.contains(&pack_ref)
    }
}

/// Pack source that scans one or more dirs on disk.
///
/// Each root contains flat packs (`<root>/<name>/init.luau` as `@<name>`) or
/// scoped packs (`<root>/<scope>/<name>/init.luau` as `@<scope>/<name>`).
/// Earlier roots win when two roots share a pack name.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DirectoryPackSource {
    packs: BTreeMap<String, ExternalPack>,
}

impl DirectoryPackSource {
    /// Scans `roots` in order and lists each pack that has an `init.luau` file.
    #[must_use]
    pub fn scan(roots: &[PathBuf]) -> Self {
        let mut packs = BTreeMap::new();
        for root in roots {
            scan_pack_root(root, &mut packs);
        }
        Self { packs }
    }

    /// Returns all found packs in sorted name order.
    pub fn packs(&self) -> impl Iterator<Item = &ExternalPack> {
        self.packs.values()
    }

    fn lookup(&self, pack_ref: &str) -> Option<&ExternalPack> {
        self.packs
            .get(pack_ref)
            .or_else(|| self.packs.get(&format!("@{pack_ref}")))
    }
}

impl PackSource for DirectoryPackSource {
    fn has_pack(&self, pack_ref: &str) -> bool {
        self.lookup(pack_ref).is_some()
    }

    fn luau_defs(&self, pack_ref: &str) -> Option<Cow<'_, str>> {
        let defs_path = self.lookup(pack_ref)?.luau_defs.as_ref()?;
        let text = fs::read_to_string(defs_path).ok()?;
        Some(Cow::Owned(text))
    }

    fn external_pack(&self, pack_ref: &str) -> Option<&ExternalPack> {
        self.lookup(pack_ref)
    }
}

/// Pack source that checks built-in `@std` packs first, then disk roots.
///
/// Built-in `@std` packs always win so disk packs cannot override them.
#[derive(Debug, Default, Clone)]
pub struct CompositePackSource {
    builtin: BuiltinPackSource,
    external: DirectoryPackSource,
}

impl CompositePackSource {
    /// Builds a layered source from an on-disk pack source.
    #[must_use]
    pub const fn new(external: DirectoryPackSource) -> Self {
        Self {
            builtin: BuiltinPackSource,
            external,
        }
    }

    /// Scans pack roots for `repo_root` in order:
    ///
    /// 1. `<repo_root>/.config/kiban/packs/`
    /// 2. `<repo_root>/.kiban/packs/`
    /// 3. `<repo_root>/.pm/kiban/`
    /// 4. `$PM_STATE_DIR/env/<manifest-hash>/kiban/` when `.config/pm.toml` or
    ///    `pm.toml` exists exclusively (matching `pm sync` out-of-tree
    ///    placement)
    /// 5. `$KIBAN_PACKS_DIR` (split with [`env::split_paths`])
    /// 6. `<bin_dir>/../share/kiban/` for dirs on `$PATH`
    #[must_use]
    pub fn for_repo(repo_root: &Path) -> Self {
        let kiban_packs = env::var_os(KIBAN_PACKS_DIR_ENV);
        let path_env = env::var_os("PATH");
        let pm_state_dir = env::var_os(PM_STATE_DIR_ENV);
        let xdg_state_home = env::var_os("XDG_STATE_HOME");
        let home = env::var_os("HOME");
        let roots = pack_roots_for_repo(
            repo_root,
            kiban_packs.as_deref(),
            path_env.as_deref(),
            PmEnv {
                pm_state_dir: pm_state_dir.as_deref(),
                xdg_state_home: xdg_state_home.as_deref(),
                home: home.as_deref(),
            },
        );
        Self::new(DirectoryPackSource::scan(&roots))
    }

    /// Returns all found on-disk packs in sorted name order.
    pub fn external_packs(&self) -> impl Iterator<Item = &ExternalPack> {
        self.external.packs()
    }
}

impl PackSource for CompositePackSource {
    fn has_pack(&self, pack_ref: &str) -> bool {
        self.builtin.has_pack(pack_ref) || self.external.has_pack(pack_ref)
    }

    fn luau_defs(&self, pack_ref: &str) -> Option<Cow<'_, str>> {
        if self.builtin.has_pack(pack_ref) {
            return self.builtin.luau_defs(pack_ref);
        }
        self.external.luau_defs(pack_ref)
    }

    fn external_pack(&self, pack_ref: &str) -> Option<&ExternalPack> {
        if self.builtin.has_pack(pack_ref) {
            return None;
        }
        self.external.external_pack(pack_ref)
    }
}

/// Returns the ordered disk pack roots for `repo_root` without `pm` state-dir
/// auto-discovery.
#[must_use]
pub fn default_pack_roots(
    repo_root: &Path,
    kiban_packs_dir: Option<&OsStr>,
    path_env: Option<&OsStr>,
) -> Vec<PathBuf> {
    pack_roots_for_repo(repo_root, kiban_packs_dir, path_env, PmEnv::default())
}

/// Returns the ordered disk pack roots for `repo_root`, including `pm`'s
/// out-of-tree state root when `<repo_root>/pm.toml` exists.
#[must_use]
pub fn pack_roots_for_repo(
    repo_root: &Path,
    kiban_packs_dir: Option<&OsStr>,
    path_env: Option<&OsStr>,
    pm_env: PmEnv<'_>,
) -> Vec<PathBuf> {
    let mut roots = vec![
        repo_root.join(".config").join("kiban").join("packs"),
        repo_root.join(".kiban").join("packs"),
        repo_root.join(".pm").join("kiban"),
    ];
    if let Some(pm_root) = pm_state_kiban_root(repo_root, pm_env)
        && pm_root.is_dir()
        && !roots.contains(&pm_root)
    {
        roots.push(pm_root);
    }
    if let Some(raw) = kiban_packs_dir {
        for dir in env::split_paths(raw) {
            if !dir.as_os_str().is_empty() && !roots.contains(&dir) {
                roots.push(dir);
            }
        }
    }
    if let Some(raw_path) = path_env {
        for bin_dir in env::split_paths(raw_path) {
            if let Some(prefix) = bin_dir.parent() {
                let share = prefix.join("share").join("kiban");
                if share.is_dir() && !roots.contains(&share) {
                    roots.push(share);
                }
            }
        }
    }
    roots
}

/// Resolves `pm`'s default out-of-tree `kiban` projection directory for
/// `<repo_root>/.config/pm.toml` or `<repo_root>/pm.toml`, matching
/// `pm-store`'s `env/<blake3-32>/kiban` layout.
///
/// Returns `None` when neither file exists or when both exist (failing closed
/// to match `pm`'s conflict rule).
#[must_use]
pub fn pm_state_kiban_root(repo_root: &Path, pm_env: PmEnv<'_>) -> Option<PathBuf> {
    let config_manifest = repo_root.join(".config").join("pm.toml");
    let root_manifest = repo_root.join("pm.toml");
    let manifest_path = match (config_manifest.is_file(), root_manifest.is_file()) {
        (true, false) => config_manifest,
        (false, true) => root_manifest,
        (true, true) | (false, false) => return None,
    };
    let state_root = pm_env
        .pm_state_dir
        .filter(|raw| !raw.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            pm_env
                .xdg_state_home
                .filter(|raw| !raw.is_empty())
                .map(|xdg| PathBuf::from(xdg).join("pm"))
        })
        .or_else(|| {
            pm_env
                .home
                .filter(|raw| !raw.is_empty())
                .map(|home| PathBuf::from(home).join(".local").join("state").join("pm"))
        })?;
    let abs = canonical_or_abs(&manifest_path)?;
    let hex = blake3::hash(abs.as_os_str().as_encoded_bytes()).to_hex();
    let short_hex = hex.as_str().get(..32)?;
    Some(state_root.join("env").join(short_hex).join("kiban"))
}

fn canonical_or_abs(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path)
        .ok()
        .or_else(|| {
            let parent = path.parent()?;
            let name = path.file_name()?;
            fs::canonicalize(parent)
                .ok()
                .map(|canon_parent| canon_parent.join(name))
        })
        .or_else(|| path.is_absolute().then(|| path.to_path_buf()))
        .or_else(|| env::current_dir().ok().map(|cwd| cwd.join(path)))
}

fn scan_pack_root(root: &Path, out: &mut BTreeMap<String, ExternalPack>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_dir() {
                return None;
            }
            let name = entry.file_name().into_string().ok()?;
            if name.starts_with('.') {
                return None;
            }
            Some((name, path))
        })
        .collect();
    dirs.sort_by(|left, right| left.0.cmp(&right.0));

    for (first, first_path) in dirs {
        let normalized = first.strip_prefix('@').unwrap_or(&first);
        if normalized.is_empty() {
            continue;
        }
        let direct_entry = first_path.join("init.luau");
        if direct_entry.is_file() {
            let pack_ref = format!("@{normalized}");
            register_external_pack(out, pack_ref, first_path, direct_entry);
            continue;
        }
        scan_namespace_dir(normalized, &first_path, out);
    }
}

fn scan_namespace_dir(namespace: &str, ns_dir: &Path, out: &mut BTreeMap<String, ExternalPack>) {
    let Ok(entries) = fs::read_dir(ns_dir) else {
        return;
    };
    let mut children: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_dir() {
                return None;
            }
            let name = entry.file_name().into_string().ok()?;
            if name.starts_with('.') {
                return None;
            }
            Some((name, path))
        })
        .collect();
    children.sort_by(|left, right| left.0.cmp(&right.0));

    for (name, pack_dir) in children {
        let entry = pack_dir.join("init.luau");
        if entry.is_file() {
            let pack_ref = format!("@{namespace}/{name}");
            register_external_pack(out, pack_ref, pack_dir, entry);
        }
    }
}

fn register_external_pack(
    out: &mut BTreeMap<String, ExternalPack>,
    pack_ref: String,
    root: PathBuf,
    entry: PathBuf,
) {
    if BUILTIN_PACKS.contains(&pack_ref.as_str()) {
        return;
    }
    let defs_candidate = root.join("types.d.luau");
    let luau_defs = defs_candidate.is_file().then_some(defs_candidate);
    out.entry(pack_ref.clone()).or_insert(ExternalPack {
        name: pack_ref,
        root,
        entry,
        luau_defs,
    });
}
