use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::error::KibanError;
use kiban_core::fs_path::parent_dir;
use kiban_core::plan::Severity;
use toml::Value as TomlValue;

use super::{RUST_STRUCTURE_RULE, normalize_rel_path};
use crate::files::DiscoveredFile;

#[derive(Debug, Default)]
struct CargoManifest {
    package: Option<PackageSection>,
    workspace: Option<WorkspaceSection>,
    lib: Option<TargetPathSection>,
    bin: Vec<TargetPathSection>,
    example: Vec<TargetPathSection>,
    bench: Vec<TargetPathSection>,
    test: Vec<TestTargetSection>,
}

#[derive(Debug)]
struct TargetPathSection {
    path: Option<String>,
}

#[derive(Debug)]
struct PackageSection {
    autotests: Option<bool>,
}

#[derive(Debug)]
struct WorkspaceSection {
    members: Vec<String>,
    exclude: Vec<String>,
}

#[derive(Debug)]
struct TestTargetSection {
    name: Option<String>,
    path: Option<String>,
    harness: Option<bool>,
}

pub(super) fn manifest_crate_roots(
    repo_root: &Path,
    discovered: &[DiscoveredFile],
) -> BTreeSet<String> {
    let mut roots = BTreeSet::new();
    for file in discovered {
        let is_manifest =
            file.display_path == "Cargo.toml" || file.display_path.ends_with("/Cargo.toml");
        if !is_manifest {
            continue;
        }
        let Some(parsed) = read_manifest(&repo_root.join(&file.display_path)) else {
            continue;
        };
        let dir = parent_dir(&file.display_path);
        for target in parsed
            .lib
            .into_iter()
            .chain(parsed.bin)
            .chain(parsed.example)
            .chain(parsed.bench)
        {
            if let Some(path) = target.path {
                roots.insert(normalize_rel_path(dir, &path));
            }
        }
    }
    roots
}

pub(super) fn evaluate_integration_binaries(
    repo_root: &Path,
    discovered: &[DiscoveredFile],
) -> Result<Vec<Diagnostic>, KibanError> {
    let manifests = workspace_manifests(repo_root, discovered)?;
    if manifests.is_empty() {
        return Ok(Vec::new());
    }

    let crate_dirs: BTreeSet<&str> = manifests
        .iter()
        .map(|entry| parent_dir(entry.as_str()))
        .collect();
    let mut tests_by_crate: BTreeMap<&str, Vec<&str>> =
        crate_dirs.iter().map(|&dir| (dir, Vec::new())).collect();

    for file in discovered {
        if !Path::new(&file.display_path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("rs"))
        {
            continue;
        }
        let Some(owner) = nearest_crate_dir(&file.display_path, &crate_dirs) else {
            continue;
        };
        let rel = strip_dir_prefix(&file.display_path, owner);
        if rel.starts_with("tests/")
            && let Some(bucket) = tests_by_crate.get_mut(owner)
        {
            bucket.push(file.display_path.as_str());
        }
    }

    let mut out = Vec::new();
    for manifest_rel in &manifests {
        let dir = parent_dir(manifest_rel.as_str());
        let crate_tests = tests_by_crate.get(dir).map_or(&[][..], Vec::as_slice);
        if crate_tests.is_empty() {
            continue;
        }
        check_crate_manifest(repo_root, manifest_rel, dir, crate_tests, &mut out);
    }

    Ok(out)
}

fn check_crate_manifest(
    repo_root: &Path,
    manifest_rel: &str,
    crate_dir: &str,
    crate_tests: &[&str],
    out: &mut Vec<Diagnostic>,
) {
    let Some(parsed) = read_manifest(&repo_root.join(manifest_rel)) else {
        return;
    };
    let Some(package) = &parsed.package else {
        return;
    };

    if package.autotests != Some(false) {
        out.push(manifest_error(
            manifest_rel,
            "missing autotests = false while tests/ has Rust files".to_owned(),
            "Set autotests = false in [package] and declare one [[test]] binary.".to_owned(),
        ));
    }

    let libtest_targets: Vec<&TestTargetSection> = parsed
        .test
        .iter()
        .filter(|entry| entry.harness != Some(false))
        .collect();
    let single_it = matches!(
        libtest_targets.as_slice(),
        [only]
            if only.name.as_deref() == Some("it")
                && only.path.as_deref() == Some("tests/it/main.rs")
    );
    if !single_it {
        out.push(manifest_error(
            manifest_rel,
            r#"declare one [[test]] with name = "it" and path = "tests/it/main.rs""#.to_owned(),
            "Group integration tests into a single binary to cut link overhead.".to_owned(),
        ));
    }

    let expected_entry = if crate_dir.is_empty() {
        "tests/it/main.rs".to_owned()
    } else {
        format!("{crate_dir}/tests/it/main.rs")
    };
    if !crate_tests.contains(&expected_entry.as_str()) {
        out.push(manifest_error(
            manifest_rel,
            format!("integration entry {expected_entry} is missing"),
            "Create tests/it/main.rs as the single integration test entry point.".to_owned(),
        ));
    }
}

pub(super) fn workspace_manifests(
    repo_root: &Path,
    discovered: &[DiscoveredFile],
) -> Result<Vec<String>, KibanError> {
    let Some(root_manifest) = read_manifest(&repo_root.join("Cargo.toml")) else {
        return Ok(Vec::new());
    };
    let mut manifests = BTreeSet::new();
    if root_manifest.package.is_some() {
        manifests.insert("Cargo.toml".to_owned());
    }

    if let Some(workspace) = &root_manifest.workspace {
        let member_globs = compile_literal_globs(&workspace.members)?;
        let exclude_globs = compile_literal_globs(&workspace.exclude)?;
        for file in discovered {
            if file.display_path == "Cargo.toml" || !file.display_path.ends_with("/Cargo.toml") {
                continue;
            }
            let dir = parent_dir(&file.display_path);
            if member_globs.is_match(dir) && !exclude_globs.is_match(dir) {
                manifests.insert(file.display_path.clone());
            }
        }
    }

    Ok(manifests.into_iter().collect())
}

fn read_manifest(path: &Path) -> Option<CargoManifest> {
    let raw = fs::read_to_string(path).ok()?;
    let doc: TomlValue = toml::from_str(&raw).ok()?;
    let table = doc.as_table()?;
    let package = table
        .get("package")
        .and_then(TomlValue::as_table)
        .map(|pkg| PackageSection {
            autotests: pkg.get("autotests").and_then(TomlValue::as_bool),
        });
    let workspace = table
        .get("workspace")
        .and_then(TomlValue::as_table)
        .map(|ws| WorkspaceSection {
            members: string_array(ws.get("members")),
            exclude: string_array(ws.get("exclude")),
        });
    let lib = table
        .get("lib")
        .and_then(TomlValue::as_table)
        .map(|sec| TargetPathSection {
            path: sec
                .get("path")
                .and_then(TomlValue::as_str)
                .map(str::to_owned),
        });
    let test = table
        .get("test")
        .and_then(TomlValue::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(TomlValue::as_table)
                .map(|sec| TestTargetSection {
                    name: sec
                        .get("name")
                        .and_then(TomlValue::as_str)
                        .map(str::to_owned),
                    path: sec
                        .get("path")
                        .and_then(TomlValue::as_str)
                        .map(str::to_owned),
                    harness: sec.get("harness").and_then(TomlValue::as_bool),
                })
                .collect()
        });
    Some(CargoManifest {
        package,
        workspace,
        lib,
        bin: target_sections(table.get("bin")),
        example: target_sections(table.get("example")),
        bench: target_sections(table.get("bench")),
        test,
    })
}

fn string_array(value: Option<&TomlValue>) -> Vec<String> {
    value.and_then(TomlValue::as_array).map_or_default(|items| {
        items
            .iter()
            .filter_map(TomlValue::as_str)
            .map(str::to_owned)
            .collect()
    })
}

fn target_sections(value: Option<&TomlValue>) -> Vec<TargetPathSection> {
    value.and_then(TomlValue::as_array).map_or_default(|items| {
        items
            .iter()
            .filter_map(TomlValue::as_table)
            .map(|sec| TargetPathSection {
                path: sec
                    .get("path")
                    .and_then(TomlValue::as_str)
                    .map(str::to_owned),
            })
            .collect()
    })
}

fn compile_literal_globs(patterns: &[String]) -> Result<GlobSet, KibanError> {
    let mut builder = GlobSetBuilder::new();
    for raw in patterns {
        let cleaned = raw
            .trim_start_matches("./")
            .trim_start_matches('/')
            .trim_end_matches('/');
        let glob = GlobBuilder::new(cleaned)
            .literal_separator(true)
            .build()
            .map_err(|err| KibanError::Eval(format!("invalid workspace glob {raw:?}: {err}")))?;
        builder.add(glob);
    }
    builder
        .build()
        .map_err(|err| KibanError::Eval(format!("failed to compile workspace globs: {err}")))
}

fn nearest_crate_dir<'a>(rel_path: &str, crate_dirs: &BTreeSet<&'a str>) -> Option<&'a str> {
    let mut current = parent_dir(rel_path);
    loop {
        if let Some(&matched) = crate_dirs.get(current) {
            return Some(matched);
        }
        if current.is_empty() {
            return None;
        }
        current = parent_dir(current);
    }
}

fn strip_dir_prefix<'a>(rel_path: &'a str, dir: &str) -> &'a str {
    if dir.is_empty() {
        return rel_path;
    }
    rel_path
        .strip_prefix(dir)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(rel_path)
}

fn manifest_error(path: &str, message: String, note: String) -> Diagnostic {
    Diagnostic {
        rule_id: RUST_STRUCTURE_RULE.to_owned(),
        path: path.to_owned(),
        span: Span {
            byte_start: 0,
            byte_end: 0,
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
        },
        severity: Severity::Error,
        message,
        note: Some(note),
        fix: None,
        related: Vec::new(),
    }
}
