//! Target path resolution and Cargo workspace dependency discovery.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use super::{ModuleEdge, ModuleNode, ModuleRole};

#[derive(Debug, Clone)]
pub(super) struct CrateMeta {
    name: String,
    dir: String,
}

pub(super) fn discover_cargo_crates(repo_root: &Path) -> Vec<CrateMeta> {
    let mut out = Vec::new();
    let root_manifest = repo_root.join("Cargo.toml");
    let Ok(text) = fs::read_to_string(&root_manifest) else {
        return out;
    };
    let Ok(parsed) = toml::from_str::<toml::Value>(&text) else {
        return out;
    };
    if let Some(pkg) = parsed
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(toml::Value::as_str)
    {
        out.push(CrateMeta {
            name: pkg.to_owned(),
            dir: String::new(),
        });
    }
    if let Some(members) = parsed
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(toml::Value::as_array)
    {
        for member in members {
            let Some(rel_dir) = member.as_str() else {
                continue;
            };
            let manifest = repo_root.join(rel_dir).join("Cargo.toml");
            let Ok(m_text) = fs::read_to_string(manifest) else {
                continue;
            };
            let Ok(m_val) = toml::from_str::<toml::Value>(&m_text) else {
                continue;
            };
            if let Some(name) = m_val
                .get("package")
                .and_then(|p| p.get("name"))
                .and_then(toml::Value::as_str)
            {
                out.push(CrateMeta {
                    name: name.to_owned(),
                    dir: rel_dir.trim_end_matches('/').to_owned(),
                });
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
    nodes: &mut Vec<ModuleNode>,
    path_to_id: &mut BTreeMap<String, usize>,
) -> usize {
    if let Some(found) = try_resolve_internal(src, specifier, crates, path_to_id) {
        return found;
    }
    let ext_key = format!("ext:{}", normalize_external_name(specifier));
    if let Some(&existing) = path_to_id.get(&ext_key) {
        return existing;
    }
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
}

fn try_resolve_internal(
    src: &ModuleNode,
    specifier: &str,
    crates: &[CrateMeta],
    path_to_id: &BTreeMap<String, usize>,
) -> Option<usize> {
    let src_dir = src.path.rsplit_once('/').map_or("", |(dir, _)| dir);

    // Relative paths (`./foo`, `../bar`, `./foo.sh`, `./bar.nix`).
    if specifier.starts_with("./") || specifier.starts_with("../") {
        let base = join_posix_relative(src_dir, specifier);
        for candidate in [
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
        ] {
            if let Some(&id) = path_to_id.get(&candidate) {
                return Some(id);
            }
        }
    }

    // Rust `mod::child` declaration.
    if let Some(child) = specifier.strip_prefix("mod::") {
        let stem = src
            .path
            .strip_suffix("/mod.rs")
            .or_else(|| src.path.strip_suffix("/lib.rs"))
            .or_else(|| src.path.strip_suffix("/main.rs"))
            .or_else(|| src.path.strip_suffix(".rs"))
            .unwrap_or(src_dir);
        for candidate in [
            format!("{stem}/{child}.rs"),
            format!("{stem}/{child}/mod.rs"),
        ] {
            if let Some(&id) = path_to_id.get(&candidate) {
                return Some(id);
            }
        }
    }

    // Rust `crate::...` or `super::...` or sibling crate `<crate_name>::...`.
    if let Some(rest) = specifier.strip_prefix("crate::") {
        let crate_dir = crates
            .iter()
            .find(|c| c.name == src.owner)
            .map_or("", |c| c.dir.as_str());
        let src_prefix =
            if crate_dir.is_empty() { "src".to_owned() } else { format!("{crate_dir}/src") };
        let seg = first_rust_segment(rest);
        for candidate in [
            format!("{src_prefix}/{seg}.rs"),
            format!("{src_prefix}/{seg}/mod.rs"),
        ] {
            if let Some(&id) = path_to_id.get(&candidate) {
                return Some(id);
            }
        }
    }
    if let Some(rest) = specifier.strip_prefix("super::") {
        let parent_dir = src_dir.rsplit_once('/').map_or("", |(p, _)| p);
        let seg = first_rust_segment(rest);
        for candidate in [
            format!("{parent_dir}/{seg}.rs"),
            format!("{parent_dir}/{seg}/mod.rs"),
            format!("{src_dir}/{seg}.rs"),
        ] {
            let trimmed = candidate.trim_start_matches('/');
            if let Some(&id) = path_to_id.get(trimmed) {
                return Some(id);
            }
        }
    }

    // Cross-crate Rust import (`kiban_core::...` -> crate `kiban-core`).
    let first_seg = first_rust_segment(specifier);
    let hyphenated = first_seg.replace('_', "-");
    for meta in crates {
        if meta.name == first_seg || meta.name == hyphenated {
            let lib_path = if meta.dir.is_empty() {
                "src/lib.rs".to_owned()
            } else {
                format!("{}/src/lib.rs", meta.dir)
            };
            if let Some(&id) = path_to_id.get(&lib_path) {
                return Some(id);
            }
        }
    }

    // Direct repo-relative match (Go internal packages, Swift modules).
    for (path, &id) in path_to_id {
        if path == specifier
            || path.ends_with(&format!("/{specifier}.go"))
            || path.contains(&format!("/{specifier}/"))
            || path.starts_with(&format!("{specifier}/"))
        {
            return Some(id);
        }
    }
    None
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

fn normalize_external_name(spec: &str) -> String {
    if let Some((first, _)) = spec.split_once("::") {
        return first.trim().to_owned();
    }
    if spec.starts_with('@') {
        let mut parts = spec.split('/');
        if let (Some(scope), Some(pkg)) = (parts.next(), parts.next()) {
            return format!("{scope}/{pkg}");
        }
    }
    spec.split('/').next().unwrap_or(spec).trim().to_owned()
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

pub(super) fn add_cargo_manifest_edges(
    repo_root: &Path,
    crates: &[CrateMeta],
    nodes: &mut Vec<ModuleNode>,
    path_to_id: &mut BTreeMap<String, usize>,
    edges: &mut Vec<ModuleEdge>,
) {
    for meta in crates {
        let manifest_path = if meta.dir.is_empty() {
            repo_root.join("Cargo.toml")
        } else {
            repo_root.join(&meta.dir).join("Cargo.toml")
        };
        let Ok(text) = fs::read_to_string(manifest_path) else {
            continue;
        };
        let Ok(parsed) = toml::from_str::<toml::Value>(&text) else {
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
            let Some(table) = parsed.get(section).and_then(toml::Value::as_table) else {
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
