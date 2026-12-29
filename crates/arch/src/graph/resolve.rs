//! Import path lookup and Cargo workspace crate graph.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use globset::GlobBuilder;
use toml::Value as TomlValue;

use super::{ModuleEdge, ModuleNode, ModuleRole};

#[derive(Debug, Clone)]
pub(super) struct CrateMeta {
    name: String,
    dir: String,
}

pub(super) fn discover_cargo_crates_with(
    entry_paths: &[&str],
    read_file: &dyn Fn(&str) -> Option<String>,
) -> Vec<CrateMeta> {
    let mut out = Vec::new();
    let Some(parsed) =
        read_file("Cargo.toml").and_then(|text| toml::from_str::<TomlValue>(&text).ok())
    else {
        return out;
    };
    if let Some(pkg) = parsed
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(TomlValue::as_str)
    {
        out.push(CrateMeta {
            name: pkg.to_owned(),
            dir: String::new(),
        });
    }
    let candidate_dirs = collect_ancestor_dirs(entry_paths);
    let mut seen_dirs = BTreeSet::new();
    if let Some(members) = parsed
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(TomlValue::as_array)
    {
        for member in members.iter().filter_map(TomlValue::as_str) {
            let trimmed = member.trim_end_matches('/');
            let matched_dirs: Vec<String> =
                if trimmed.contains('*') || trimmed.contains('?') || trimmed.contains('[') {
                    GlobBuilder::new(trimmed)
                        .literal_separator(true)
                        .build()
                        .ok()
                        .map_or_else(Vec::new, |glob| {
                            let matcher = glob.compile_matcher();
                            candidate_dirs
                                .iter()
                                .filter(|dir| matcher.is_match(dir.as_str()))
                                .cloned()
                                .collect()
                        })
                } else {
                    vec![trimmed.to_owned()]
                };
            for dir in matched_dirs {
                if !seen_dirs.insert(dir.clone()) {
                    continue;
                }
                let manifest_rel = format!("{dir}/Cargo.toml");
                let Some(m_text) = read_file(&manifest_rel) else {
                    continue;
                };
                let Ok(m_val) = toml::from_str::<TomlValue>(&m_text) else {
                    continue;
                };
                if let Some(name) = m_val
                    .get("package")
                    .and_then(|p| p.get("name"))
                    .and_then(TomlValue::as_str)
                {
                    out.push(CrateMeta {
                        name: name.to_owned(),
                        dir,
                    });
                }
            }
        }
    }
    // Sort longest directory prefix first for accurate owner lookup.
    out.sort_by(|a, b| {
        b.dir
            .len()
            .cmp(&a.dir.len())
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

fn collect_ancestor_dirs(entry_paths: &[&str]) -> BTreeSet<String> {
    let mut dirs = BTreeSet::new();
    for path in entry_paths {
        let mut cur = *path;
        while let Some((parent, _)) = cur.rsplit_once('/') {
            if parent.is_empty() {
                break;
            }
            dirs.insert(parent.to_owned());
            cur = parent;
        }
    }
    dirs
}

/// Maps Go dirs and Swift targets to node IDs.
pub(super) fn build_dir_index(
    nodes: &[ModuleNode],
    read_file: &dyn Fn(&str) -> Option<String>,
) -> BTreeMap<String, usize> {
    let go_module = read_file("go.mod").and_then(|text| {
        text.lines()
            .find_map(|line| line.trim().strip_prefix("module ").map(str::trim))
            .filter(|m| !m.is_empty())
            .map(str::to_owned)
    });

    let mut index = BTreeMap::new();
    for node in nodes {
        if has_ext(&node.path, "go") {
            if let Some((dir, _)) = node.path.rsplit_once('/')
                && !dir.is_empty()
                && let Some(ref module_prefix) = go_module
            {
                index
                    .entry(format!("{module_prefix}/{dir}"))
                    .or_insert(node.id);
            }
        } else if has_ext(&node.path, "swift")
            && let Some(rest) = node.path.strip_prefix("Sources/")
            && let Some((target, _)) = rest.split_once('/')
            && !target.is_empty()
        {
            index.entry(target.to_owned()).or_insert(node.id);
        }
    }
    index
}

fn has_ext(path: &str, expected: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(expected))
}

pub(super) fn owner_for_path(path: &str, crates: &[CrateMeta]) -> String {
    for meta in crates {
        if meta.dir.is_empty() {
            continue;
        }
        if path == meta.dir || path.starts_with(&format!("{}/", meta.dir)) {
            return meta.name.clone();
        }
    }
    if let Some((first, _)) = path.split_once('/') {
        return first.to_owned();
    }
    "root".to_owned()
}

pub(super) fn module_key_for_path(path: &str, owner: &str) -> String {
    let trimmed = path
        .strip_suffix(".rs")
        .or_else(|| path.strip_suffix(".tsx"))
        .or_else(|| path.strip_suffix(".ts"))
        .or_else(|| path.strip_suffix(".js"))
        .or_else(|| path.strip_suffix(".go"))
        .or_else(|| path.strip_suffix("/__init__.py"))
        .or_else(|| path.strip_suffix(".py"))
        .or_else(|| path.strip_suffix(".pyi"))
        .or_else(|| path.strip_suffix(".swift"))
        .or_else(|| path.strip_suffix(".nix"))
        .or_else(|| path.strip_suffix(".sh"))
        .or_else(|| path.strip_suffix(".luau"))
        .unwrap_or(path);
    if trimmed.is_empty() { owner.to_owned() } else { trimmed.to_owned() }
}

pub(super) fn resolve_or_create_target(
    src: &ModuleNode,
    specifier: &str,
    crates: &[CrateMeta],
    dir_index: &BTreeMap<String, usize>,
    nodes: &mut Vec<ModuleNode>,
    path_to_id: &mut BTreeMap<String, usize>,
) -> Option<usize> {
    try_resolve_internal(src, specifier, crates, dir_index, path_to_id).or_else(|| {
        (!is_internal_only_specifier(src, specifier)).then(|| {
            let ext_key = format!("ext:{}", normalize_external_name(specifier, &src.path));
            *path_to_id.entry(ext_key.clone()).or_insert_with(|| {
                let id = nodes.len();
                nodes.push(ModuleNode {
                    id,
                    path: ext_key.clone(),
                    module_key: ext_key.clone(),
                    owner: ext_key,
                    role: ModuleRole::External,
                    parse_healthy: true,
                    stub_hash: [0u8; 32],
                });
                id
            })
        })
    })
}

fn is_internal_only_specifier(src: &ModuleNode, specifier: &str) -> bool {
    is_rust_internal_specifier(specifier)
        || (is_python_path(&src.path) && specifier.starts_with('.'))
}

fn is_python_path(path: &str) -> bool {
    has_ext(path, "py") || has_ext(path, "pyi")
}

fn is_python_package_init(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case("__init__.py") || name.eq_ignore_ascii_case("__init__.pyi")
        })
}

fn is_rust_internal_specifier(specifier: &str) -> bool {
    specifier.starts_with("self::")
        || specifier.starts_with("crate::")
        || specifier.starts_with("super::")
        || specifier.starts_with("mod::")
        || matches!(specifier, "self" | "crate" | "super")
}

pub(super) fn expand_rust_group_specifiers(specifier: &str) -> Vec<String> {
    if let Some((prefix, rest)) = specifier.split_once("::{")
        && let Some(inner) = rest.strip_suffix('}')
    {
        let parts = split_top_level_commas(inner);
        let items: Vec<String> = parts
            .into_iter()
            .map(strip_rust_alias)
            .filter(|item| !item.is_empty())
            .flat_map(|item| {
                if item == "self" {
                    vec![prefix.to_owned()]
                } else {
                    expand_rust_group_specifiers(&format!("{prefix}::{item}"))
                }
            })
            .collect();
        if !items.is_empty() {
            return items;
        }
    }
    vec![strip_rust_alias(specifier).to_owned()]
}

fn split_top_level_commas(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in input.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                if let Some(seg) = input.get(start..idx) {
                    parts.push(seg);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    if let Some(tail) = input.get(start..) {
        parts.push(tail);
    }
    parts
}

fn strip_rust_alias(item: &str) -> &str {
    item.trim().split(" as ").next().unwrap_or("").trim()
}

fn try_resolve_internal(
    src: &ModuleNode,
    specifier: &str,
    crates: &[CrateMeta],
    dir_index: &BTreeMap<String, usize>,
    path_to_id: &BTreeMap<String, usize>,
) -> Option<usize> {
    let src_dir = src.path.rsplit_once('/').map_or("", |(dir, _)| dir);
    resolve_relative_specifier(src_dir, specifier, path_to_id)
        .or_else(|| resolve_python_specifier(src, src_dir, specifier, path_to_id))
        .or_else(|| resolve_rust_local_specifier(src, src_dir, specifier, crates, path_to_id))
        .or_else(|| resolve_workspace_crate_specifier(specifier, crates, path_to_id))
        .or_else(|| resolve_bare_specifier(src, specifier, dir_index, path_to_id))
}

fn resolve_python_specifier(
    src: &ModuleNode,
    src_dir: &str,
    specifier: &str,
    path_to_id: &BTreeMap<String, usize>,
) -> Option<usize> {
    if !is_python_path(&src.path) {
        return None;
    }
    let dot_count = specifier.bytes().take_while(|&b| b == b'.').count();
    let rest = specifier.get(dot_count..).unwrap_or("");
    let rel_path = rest.replace('.', "/");
    match (dot_count, rel_path.is_empty()) {
        (0, true) => None,
        (0, false) => find_python_module(&rel_path, path_to_id)
            .or_else(|| find_python_module(&format!("src/{rel_path}"), path_to_id))
            .or_else(|| {
                let (parent, _) = rel_path.rsplit_once('/')?;
                find_python_module(parent, path_to_id)
                    .or_else(|| find_python_module(&format!("src/{parent}"), path_to_id))
            })
            .filter(|&id| id != src.id || is_python_package_init(&src.path)),
        (dots, _) => {
            let mut parts: Vec<&str> = src_dir.split('/').filter(|s| !s.is_empty()).collect();
            for _ in 1..dots {
                let _ = parts.pop();
            }
            let package = parts.join("/");
            let has_rel = !rel_path.is_empty();
            let full = match (package.is_empty(), has_rel) {
                (_, false) => package,
                (true, true) => rel_path,
                (false, true) => format!("{package}/{rel_path}"),
            };
            find_python_module(&full, path_to_id)
                .or_else(|| {
                    has_rel
                        .then(|| {
                            let fallback = full.rsplit_once('/').map_or("", |(p, _)| p);
                            find_python_module(fallback, path_to_id)
                        })
                        .flatten()
                })
                .filter(|&id| id != src.id)
        }
    }
}

fn find_python_module(base: &str, path_to_id: &BTreeMap<String, usize>) -> Option<usize> {
    let clean = base.trim_start_matches('/');
    if clean.is_empty() {
        return ["__init__.py", "__init__.pyi"]
            .into_iter()
            .find_map(|candidate| path_to_id.get(candidate).copied());
    }
    [
        format!("{clean}.py"),
        format!("{clean}.pyi"),
        format!("{clean}/__init__.py"),
        format!("{clean}/__init__.pyi"),
    ]
    .into_iter()
    .find_map(|candidate| path_to_id.get(&candidate).copied())
}

fn resolve_relative_specifier(
    src_dir: &str,
    specifier: &str,
    path_to_id: &BTreeMap<String, usize>,
) -> Option<usize> {
    if !specifier.starts_with("./") && !specifier.starts_with("../") {
        return None;
    }
    let base = join_posix_relative(src_dir, specifier);
    [
        base.clone(),
        format!("{base}.rs"),
        format!("{base}/mod.rs"),
        format!("{base}.ts"),
        format!("{base}.tsx"),
        format!("{base}.js"),
        format!("{base}/index.ts"),
        format!("{base}/index.tsx"),
        format!("{base}/index.js"),
        format!("{base}.luau"),
        format!("{base}.nix"),
        format!("{base}/default.nix"),
        format!("{base}.sh"),
    ]
    .into_iter()
    .find_map(|candidate| path_to_id.get(&candidate).copied())
}

fn resolve_rust_local_specifier(
    src: &ModuleNode,
    src_dir: &str,
    specifier: &str,
    crates: &[CrateMeta],
    path_to_id: &BTreeMap<String, usize>,
) -> Option<usize> {
    match specifier.split_once("::") {
        Some(("mod", child)) => {
            find_rust_module(module_stem_dir(&src.path, src_dir), child, path_to_id)
        }
        Some(("self", rest)) => find_rust_module(
            module_stem_dir(&src.path, src_dir),
            first_rust_segment(rest),
            path_to_id,
        ),
        Some(("crate", rest)) => {
            let crate_dir = crates
                .iter()
                .find(|c| c.name == src.owner)
                .map_or("", |c| c.dir.as_str());
            let src_prefix =
                if crate_dir.is_empty() { "src".to_owned() } else { format!("{crate_dir}/src") };
            find_rust_module(&src_prefix, first_rust_segment(rest), path_to_id)
        }
        Some(("super", rest)) => resolve_rust_super(&src.path, src_dir, rest, path_to_id),
        Some(_) | None => None,
    }
}

fn find_rust_module(
    base: &str,
    segment: &str,
    path_to_id: &BTreeMap<String, usize>,
) -> Option<usize> {
    [
        format!("{base}/{segment}.rs"),
        format!("{base}/{segment}/mod.rs"),
    ]
    .into_iter()
    .find_map(|candidate| path_to_id.get(&candidate).copied())
}

fn resolve_workspace_crate_specifier(
    specifier: &str,
    crates: &[CrateMeta],
    path_to_id: &BTreeMap<String, usize>,
) -> Option<usize> {
    let first_seg = first_rust_segment(specifier);
    let hyphenated = first_seg.replace('_', "-");
    crates
        .iter()
        .filter(|meta| meta.name == first_seg || meta.name == hyphenated)
        .find_map(|meta| {
            let lib_path = if meta.dir.is_empty() {
                "src/lib.rs".to_owned()
            } else {
                format!("{}/src/lib.rs", meta.dir)
            };
            path_to_id.get(&lib_path).copied()
        })
}

fn resolve_bare_specifier(
    src: &ModuleNode,
    specifier: &str,
    dir_index: &BTreeMap<String, usize>,
    path_to_id: &BTreeMap<String, usize>,
) -> Option<usize> {
    // Qualified Rust paths that did not match a local crate are external
    // (`std::`, `serde::`).
    if specifier.contains("::") {
        return None;
    }
    path_to_id.get(specifier).copied().or_else(|| {
        if has_ext(&src.path, "go") || has_ext(&src.path, "swift") {
            dir_index.get(specifier).copied()
        } else {
            None
        }
    })
}

fn module_stem_dir<'a>(src_path: &'a str, src_dir: &'a str) -> &'a str {
    src_path
        .strip_suffix("/mod.rs")
        .or_else(|| src_path.strip_suffix("/lib.rs"))
        .or_else(|| src_path.strip_suffix("/main.rs"))
        .or_else(|| src_path.strip_suffix(".rs"))
        .unwrap_or(src_dir)
}

fn resolve_rust_super(
    src_path: &str,
    src_dir: &str,
    rest: &str,
    path_to_id: &BTreeMap<String, usize>,
) -> Option<usize> {
    let parent_dir = src_dir.rsplit_once('/').map_or("", |(p, _)| p);
    let seg = first_rust_segment(rest);
    let is_mod_rs = src_path.ends_with("/mod.rs") || src_path == "mod.rs";
    let candidates = if is_mod_rs {
        [
            format!("{parent_dir}/{seg}.rs"),
            format!("{parent_dir}/{seg}/mod.rs"),
            format!("{parent_dir}.rs"),
            format!("{parent_dir}/mod.rs"),
            format!("{src_dir}/{seg}.rs"),
            format!("{src_dir}/{seg}/mod.rs"),
        ]
    } else {
        [
            format!("{src_dir}/{seg}.rs"),
            format!("{src_dir}/{seg}/mod.rs"),
            format!("{src_dir}.rs"),
            format!("{src_dir}/mod.rs"),
            format!("{parent_dir}/{seg}.rs"),
            format!("{parent_dir}/{seg}/mod.rs"),
        ]
    };
    candidates
        .into_iter()
        .find_map(|c| path_to_id.get(c.trim_start_matches('/')).copied())
}

fn first_rust_segment(spec: &str) -> &str {
    spec.split("::")
        .next()
        .unwrap_or("")
        .split('{')
        .next()
        .unwrap_or("")
        .trim()
}

fn normalize_external_name(spec: &str, src_path: &str) -> String {
    match spec.split_once("::") {
        Some((first, _)) => first.trim().to_owned(),
        None if spec.starts_with('@') => {
            let mut parts = spec.split('/');
            match (parts.next(), parts.next()) {
                (Some(scope), Some(pkg)) => format!("{scope}/{pkg}"),
                _ => spec.trim().to_owned(),
            }
        }
        None => {
            let head = spec.split('/').next().unwrap_or(spec).trim();
            if is_python_path(src_path) && !spec.contains('/') && !head.starts_with('.') {
                head.split('.').next().unwrap_or(head).trim().to_owned()
            } else {
                head.to_owned()
            }
        }
    }
}

fn join_posix_relative(base_dir: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = base_dir.split('/').filter(|s| !s.is_empty()).collect();
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                let _ = parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

pub(super) fn add_cargo_manifest_edges_with(
    read_file: &dyn Fn(&str) -> Option<String>,
    crates: &[CrateMeta],
    nodes: &mut Vec<ModuleNode>,
    path_to_id: &mut BTreeMap<String, usize>,
    edges: &mut Vec<ModuleEdge>,
) {
    for meta in crates {
        let manifest_rel = if meta.dir.is_empty() {
            "Cargo.toml".to_owned()
        } else {
            format!("{}/Cargo.toml", meta.dir)
        };
        let Some(text) = read_file(&manifest_rel) else {
            continue;
        };
        let Ok(parsed) = toml::from_str::<TomlValue>(&text) else {
            continue;
        };
        let src_lib = if meta.dir.is_empty() {
            "src/lib.rs".to_owned()
        } else {
            format!("{}/src/lib.rs", meta.dir)
        };
        let Some(&src_id) = path_to_id.get(&src_lib) else {
            continue;
        };
        for (section, is_dev) in [("dependencies", false), ("dev-dependencies", true)] {
            let Some(table) = parsed.get(section).and_then(TomlValue::as_table) else {
                continue;
            };
            for dep_name in table.keys() {
                if let Some(target_meta) = crates.iter().find(|c| c.name == *dep_name) {
                    let dst_lib = if target_meta.dir.is_empty() {
                        "src/lib.rs".to_owned()
                    } else {
                        format!("{}/src/lib.rs", target_meta.dir)
                    };
                    if let Some(&dst_id) = path_to_id.get(&dst_lib)
                        && dst_id != src_id
                    {
                        edges.push(ModuleEdge {
                            from: src_id,
                            to: dst_id,
                            raw_specifier: format!("cargo:{dep_name}"),
                            line: 0,
                            is_indirect: false,
                            is_dev,
                        });
                    }
                } else if !is_dev {
                    let ext_key = format!("ext:{dep_name}");
                    let dst_id = if let Some(&existing) = path_to_id.get(&ext_key) {
                        existing
                    } else {
                        let id = nodes.len();
                        path_to_id.insert(ext_key.clone(), id);
                        nodes.push(ModuleNode {
                            id,
                            path: ext_key.clone(),
                            module_key: ext_key.clone(),
                            owner: ext_key,
                            role: ModuleRole::External,
                            parse_healthy: true,
                            stub_hash: [0u8; 32],
                        });
                        id
                    };
                    edges.push(ModuleEdge {
                        from: src_id,
                        to: dst_id,
                        raw_specifier: format!("cargo:{dep_name}"),
                        line: 0,
                        is_indirect: false,
                        is_dev: false,
                    });
                }
            }
        }
    }
}
