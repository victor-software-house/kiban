//! Writes Rust pack tables from `catalog/packs.toml` with Askama.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::{env, fs};

use askama::Template;
use serde::Deserialize;

const GROUP_ORDER: &[(&str, &str)] = &[
    ("code", "CODE_PACKS"),
    ("rust", "RUST_PACKS"),
    ("shell", "SHELL_PACKS"),
    ("nix", "NIX_PACKS"),
    ("swift", "SWIFT_PACKS"),
    ("luau", "LUAU_PACKS"),
    ("workflows", "WORKFLOW_PACKS"),
    ("mise", "MISE_PACKS"),
    ("openspec", "OPENSPEC_PACKS"),
    ("strict", "STRICT_PACKS"),
];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackCatalog {
    pack: Vec<PackEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackEntry {
    name: String,
    #[serde(default)]
    groups: Vec<String>,
}

struct GroupView {
    key: &'static str,
    const_name: &'static str,
    names: Vec<String>,
}

#[derive(Template)]
#[template(path = "packs.rs.j2")]
struct PacksTemplate {
    builtin: Vec<String>,
    groups: Vec<GroupView>,
}

fn main() -> ExitCode {
    let check_only = env::args().skip(1).any(|arg| arg == "--check");
    let root = repo_root();
    match run(&root, check_only) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("kiban-codegen: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn repo_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .map_or(manifest_dir.clone(), Path::to_path_buf)
}

fn run(root: &Path, check_only: bool) -> Result<(), String> {
    let catalog_path = root.join("catalog/packs.toml");
    let raw = fs::read_to_string(&catalog_path)
        .map_err(|err| format!("cannot read {}: {err}", catalog_path.display()))?;
    let catalog: PackCatalog =
        toml::from_str(&raw).map_err(|err| format!("invalid {}: {err}", catalog_path.display()))?;

    let mut builtin = Vec::with_capacity(catalog.pack.len() * 2);
    for entry in &catalog.pack {
        builtin.push(format!("@std/{}", entry.name));
    }
    for entry in &catalog.pack {
        builtin.push(entry.name.clone());
    }

    let mut by_group: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for entry in &catalog.pack {
        for group in &entry.groups {
            by_group
                .entry(group.as_str())
                .or_default()
                .push(entry.name.as_str());
        }
    }

    if let Some(unknown) = by_group
        .keys()
        .find(|key| !GROUP_ORDER.iter().any(|(known, _)| known == *key))
    {
        return Err(format!(
            "unknown group `{unknown}` in {}",
            catalog_path.display()
        ));
    }

    let mut groups = Vec::with_capacity(GROUP_ORDER.len());
    for &(key, const_name) in GROUP_ORDER {
        let members = by_group.get(key).map_or(&[][..], Vec::as_slice);
        let mut names = Vec::with_capacity(members.len() * 2);
        for &name in members {
            names.push(format!("@std/{name}"));
        }
        for &name in members {
            names.push(name.to_owned());
        }
        groups.push(GroupView {
            key,
            const_name,
            names,
        });
    }

    let rendered = format!(
        "{}\n",
        PacksTemplate { builtin, groups }
            .render()
            .map_err(|err| format!("template render failed: {err}"))?
    );

    let target = root.join("crates/core/src/pack/generated.rs");
    if check_only {
        let existing = fs::read_to_string(&target)
            .map_err(|err| format!("cannot read {}: {err}", target.display()))?;
        if existing != rendered {
            return Err(format!(
                "{} is out of date; run `mise run codegen`",
                target.display()
            ));
        }
        return Ok(());
    }

    fs::write(&target, rendered).map_err(|err| format!("cannot write {}: {err}", target.display()))
}
