//! Crate scan and dep edges from Cargo files.

use std::collections::{BTreeMap, BTreeSet};

use globset::GlobBuilder;
use toml::Value as TomlValue;

use super::ensure_external_node;
use crate::graph::{ModuleEdge, ModuleNode};

#[derive(Debug, Clone)]
pub(in crate::graph) struct CrateMeta {
    pub(super) name: String,
    pub(super) dir: String,
}

pub(in crate::graph) fn discover_cargo_crates_with(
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

pub(in crate::graph) fn owner_for_path(path: &str, crates: &[CrateMeta]) -> String {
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

pub(in crate::graph) fn add_cargo_manifest_edges_with(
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
                    let dst_id =
                        ensure_external_node(&format!("ext:{dep_name}"), nodes, path_to_id);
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
