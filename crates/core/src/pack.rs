//! Rule pack lookup trait, built-in `@std` lists, and disk pack search.

#[rustfmt::skip]
mod generated;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::{env, fs};

pub use self::generated::{
    BUILTIN_PACKS, CODE_PACKS, LUAU_PACKS, MISE_PACKS, NIX_PACKS, OPENSPEC_PACKS, RUST_PACKS,
    SHELL_PACKS, WORKFLOW_PACKS,
};

/// Env var naming colon-separated external pack roots (set by `pm env`).
pub const KIBAN_PACKS_DIR_ENV: &str = "KIBAN_PACKS_DIR";

/// On-disk Luau rule pack loaded from `.kiban/packs`, `.pm/kiban`, or
/// `share/kiban`.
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
    /// 1. `<repo_root>/.kiban/packs/`
    /// 2. `<repo_root>/.pm/kiban/`
    /// 3. `$KIBAN_PACKS_DIR` (split with [`env::split_paths`])
    /// 4. `<bin_dir>/../share/kiban/` for dirs on `$PATH`
    #[must_use]
    pub fn for_repo(repo_root: &Path) -> Self {
        let roots = default_pack_roots(
            repo_root,
            env::var_os(KIBAN_PACKS_DIR_ENV).as_deref(),
            env::var_os("PATH").as_deref(),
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

/// Returns the ordered disk pack roots for `repo_root`.
#[must_use]
pub fn default_pack_roots(
    repo_root: &Path,
    kiban_packs_dir: Option<&OsStr>,
    path_env: Option<&OsStr>,
) -> Vec<PathBuf> {
    let mut roots = vec![
        repo_root.join(".kiban").join("packs"),
        repo_root.join(".pm").join("kiban"),
    ];
    if let Some(raw) = kiban_packs_dir {
        for dir in env::split_paths(raw) {
            if !dir.as_os_str().is_empty() {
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
        let direct_entry = first_path.join("init.luau");
        if direct_entry.is_file() {
            let pack_ref = format!("@{first}");
            register_external_pack(out, pack_ref, first_path, direct_entry);
            continue;
        }
        scan_namespace_dir(&first, &first_path, out);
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
