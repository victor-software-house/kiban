//! Pinned Rust toolchain agreement checks (`rust/toolchain`).

use std::{fs, path::Path};

use kiban_core::{diagnostic::Diagnostic, error::KibanError, plan::Severity};
use toml::{Value as TomlValue, map::Map as TomlMap};

use super::{RUST_TOOLCHAIN_RULE, is_fixture_manifest};
use crate::{checks::file_diag, files::DiscoveredFile};

/// Checks that `mise.toml`, `rust-toolchain.toml`, and every workspace
/// `Cargo.toml` `rust-version` pin the exact same stable Rust version.
///
/// # Errors
///
/// Fails with [`KibanError`] when reading manifest files fails.
pub fn check_rust_toolchain(
    repo_root: &Path,
    discovered: &[DiscoveredFile],
) -> Result<Vec<Diagnostic>, KibanError> {
    let mut out = Vec::new();
    let mise_rust = read_mise_rust_version(repo_root)?;
    let toolchain_channel = read_rust_toolchain_channel(repo_root)?;

    if let (Some(mise_ver), Some(tc_ver)) = (&mise_rust, &toolchain_channel)
        && mise_ver != tc_ver
    {
        out.push(file_diag(
            RUST_TOOLCHAIN_RULE,
            "rust-toolchain.toml",
            Severity::Error,
            format!("mise.toml pins rust {mise_ver}, but rust-toolchain.toml pins {tc_ver}"),
            Some("Align [tools].rust in mise.toml with [toolchain].channel.".to_owned()),
        ));
    }

    let Some(expected_version) = toolchain_channel.or(mise_rust) else {
        return Ok(out);
    };

    let root_manifest_path = repo_root.join("Cargo.toml");
    let root_workspace_rust_version = if root_manifest_path.is_file() {
        let raw = fs::read_to_string(&root_manifest_path)
            .map_err(|err| KibanError::io(&root_manifest_path, err))?;
        toml::from_str::<TomlValue>(&raw).ok().and_then(|doc| {
            doc.get("workspace")?
                .get("package")?
                .get("rust-version")?
                .as_str()
                .map(str::to_owned)
        })
    } else {
        None
    };

    for file in discovered {
        let is_manifest =
            file.display_path == "Cargo.toml" || file.display_path.ends_with("/Cargo.toml");
        if !is_manifest || is_fixture_manifest(&file.display_path) {
            continue;
        }
        let raw = fs::read_to_string(&file.path).map_err(|err| KibanError::io(&file.path, err))?;
        let Ok(doc) = toml::from_str::<TomlValue>(&raw) else {
            continue;
        };
        let Some(pkg) = doc.get("package").and_then(TomlValue::as_table) else {
            continue;
        };
        let pkg_name = pkg
            .get("name")
            .and_then(TomlValue::as_str)
            .unwrap_or(&file.display_path);
        let actual = resolve_rust_version(pkg, root_workspace_rust_version.as_deref());
        if actual.as_deref() != Some(expected_version.as_str()) {
            let found = actual.as_deref().unwrap_or("<missing>");
            out.push(file_diag(
                RUST_TOOLCHAIN_RULE,
                &file.display_path,
                Severity::Error,
                format!(
                    "rust-version in {pkg_name} is {found}, differing from pinned stable {expected_version}"
                ),
                None,
            ));
        }
    }

    Ok(out)
}

fn read_mise_rust_version(repo_root: &Path) -> Result<Option<String>, KibanError> {
    let path = repo_root.join("mise.toml");
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path).map_err(|err| KibanError::io(&path, err))?;
    Ok(toml::from_str::<TomlValue>(&raw).ok().and_then(|doc| {
        doc.get("tools")
            .and_then(|t| t.get("rust"))
            .and_then(extract_mise_rust_version)
            .map(str::to_owned)
    }))
}

fn extract_mise_rust_version(val: &TomlValue) -> Option<&str> {
    match val {
        TomlValue::String(s) => Some(s.as_str()),
        TomlValue::Table(tbl) => tbl.get("version").and_then(TomlValue::as_str),
        TomlValue::Array(items) => items.iter().find_map(|item| {
            let ver = extract_mise_rust_version(item)?;
            (!ver.starts_with("nightly")).then_some(ver)
        }),
        TomlValue::Integer(_)
        | TomlValue::Float(_)
        | TomlValue::Boolean(_)
        | TomlValue::Datetime(_) => None,
    }
}

fn read_rust_toolchain_channel(repo_root: &Path) -> Result<Option<String>, KibanError> {
    let path = repo_root.join("rust-toolchain.toml");
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path).map_err(|err| KibanError::io(&path, err))?;
    Ok(toml::from_str::<TomlValue>(&raw).ok().and_then(|doc| {
        doc.get("toolchain")
            .and_then(|t| t.get("channel"))
            .and_then(TomlValue::as_str)
            .map(str::to_owned)
    }))
}

fn resolve_rust_version(
    pkg: &TomlMap<String, TomlValue>,
    workspace_ver: Option<&str>,
) -> Option<String> {
    match pkg.get("rust-version")? {
        TomlValue::String(s) => Some(s.clone()),
        TomlValue::Table(t) if t.get("workspace").and_then(TomlValue::as_bool) == Some(true) => {
            workspace_ver.map(str::to_owned)
        }
        TomlValue::Table(_)
        | TomlValue::Integer(_)
        | TomlValue::Float(_)
        | TomlValue::Boolean(_)
        | TomlValue::Datetime(_)
        | TomlValue::Array(_) => None,
    }
}
