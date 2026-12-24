//! Renders shared functions, call sites, and cross-file imports.

use std::path::Path;

use kiban_syntax::lang::Language;

use super::dataflow::{ExitPlan, RustReturnShape};

pub(super) struct WrappedSnippet {
    pub(super) code: String,
    pub(super) start: usize,
    pub(super) end: usize,
}

pub(super) fn wrap_for_parse(lang: Language, slice: &str) -> WrappedSnippet {
    match lang {
        Language::Rust => {
            let prefix = "fn __kiban_au__() { ";
            let suffix = " }";
            WrappedSnippet {
                code: format!("{prefix}{slice}{suffix}"),
                start: prefix.len(),
                end: prefix.len() + slice.len(),
            }
        }
        Language::TypeScript | Language::Tsx => {
            let prefix = "function __kiban_au__() { ";
            let suffix = " }";
            WrappedSnippet {
                code: format!("{prefix}{slice}{suffix}"),
                start: prefix.len(),
                end: prefix.len() + slice.len(),
            }
        }
        Language::Go => {
            let prefix = "package p; func __kiban_au__() { ";
            let suffix = " }";
            WrappedSnippet {
                code: format!("{prefix}{slice}{suffix}"),
                start: prefix.len(),
                end: prefix.len() + slice.len(),
            }
        }
        Language::Swift
        | Language::Luau
        | Language::Nix
        | Language::Bash
        | Language::Toml
        | Language::Yaml => WrappedSnippet {
            code: slice.to_owned(),
            start: 0,
            end: slice.len(),
        },
    }
}

pub(super) fn supports_helper_synthesis(lang: Language) -> bool {
    matches!(
        lang,
        Language::Rust | Language::TypeScript | Language::Tsx | Language::Go | Language::Luau
    )
}

pub(super) fn render_shared_fn(
    lang: Language,
    name: &str,
    params: &[(String, String)],
    body_tokens: &[String],
    exit: &ExitPlan,
) -> String {
    let body = body_tokens.join(" ");
    match lang {
        Language::Rust => {
            let typed_params = params
                .iter()
                .map(|(p, ty)| format!("{p}: {ty}"))
                .collect::<Vec<_>>()
                .join(", ");
            let ret = match exit.rust_return {
                Some(RustReturnShape::Bool) => " -> bool",
                Some(RustReturnShape::TryOperator | RustReturnShape::Result) => {
                    " -> Result<(), Box<dyn std::error::Error>>"
                }
                Some(
                    RustReturnShape::Plain
                    | RustReturnShape::OptionControlFlow
                    | RustReturnShape::OptionOutput,
                )
                | None => "",
            };
            let header = format!("pub fn {name}({typed_params}){ret} {{");
            [header, format!("    {body}"), "}".to_owned()].join("\n")
        }
        Language::TypeScript | Language::Tsx => {
            let typed_params = params
                .iter()
                .map(|(p, _)| p.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let header = format!("export function {name}({typed_params}) {{");
            [header, format!("  {body}"), "}".to_owned()].join("\n")
        }
        Language::Go => {
            let typed_params = params
                .iter()
                .map(|(p, ty)| format!("{p} {ty}"))
                .collect::<Vec<_>>()
                .join(", ");
            let header = format!("func {name}({typed_params}) {{");
            [header, format!("\t{body}"), "}".to_owned()].join("\n")
        }
        Language::Luau => {
            let typed_params = params
                .iter()
                .map(|(p, _)| p.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let header = format!("local function {name}({typed_params})");
            [header, format!("  {body}"), "end".to_owned()].join("\n")
        }
        Language::Swift | Language::Nix | Language::Bash | Language::Toml | Language::Yaml => {
            String::new()
        }
    }
}

pub(super) fn render_call_site(
    lang: Language,
    name: &str,
    args: &[String],
    exit: &ExitPlan,
) -> String {
    let joined = args.join(", ");
    match lang {
        Language::Rust if matches!(exit.rust_return, Some(RustReturnShape::TryOperator)) => {
            format!("{name}({joined})?;")
        }
        Language::Rust | Language::TypeScript | Language::Tsx => format!("{name}({joined});"),
        Language::Go
        | Language::Swift
        | Language::Luau
        | Language::Nix
        | Language::Bash
        | Language::Toml
        | Language::Yaml => format!("{name}({joined})"),
    }
}

/// Builds an import line when a call site lives in another file.
/// Returns `Err` when cross-file import cannot be written safely.
pub(super) fn cross_file_import_line(
    lang: Language,
    site_path: &str,
    target_module: &str,
    helper_name: &str,
) -> Result<Option<String>, String> {
    if site_path == target_module {
        return Ok(None);
    }
    match lang {
        Language::Rust => Ok(Some(rust_import_line(
            site_path,
            target_module,
            helper_name,
        ))),
        Language::TypeScript | Language::Tsx => {
            let rel = relative_module_spec(site_path, target_module);
            Ok(Some(format!(
                "import {{ {helper_name} }} from \"{rel}\";\n"
            )))
        }
        Language::Luau => Err(format!(
            "cross-file Luau extraction from {site_path} to {target_module} requires an explicit export table"
        )),
        Language::Go => {
            let site_dir = Path::new(site_path)
                .parent()
                .unwrap_or_else(|| Path::new(""));
            let target_dir = Path::new(target_module)
                .parent()
                .unwrap_or_else(|| Path::new(""));
            if site_dir == target_dir {
                Ok(None)
            } else {
                Err(format!(
                    "cross-package Go extraction from {site_path} to {target_module} is unsupported"
                ))
            }
        }
        Language::Swift | Language::Nix | Language::Bash | Language::Toml | Language::Yaml => {
            Err(format!("cross-file import unsupported for {lang:?}"))
        }
    }
}

/// Computes the byte offset where an import statement should be inserted.
/// In Rust, skips leading `//!` inner doc comments, `#![...]` inner
/// attributes, and blank lines so `use` never triggers E0753.
pub(super) fn import_insert_offset(lang: Language, source: &str) -> usize {
    if lang != Language::Rust {
        return 0;
    }
    let mut offset = 0usize;
    let mut in_inner_attr = false;
    let mut in_block_comment = false;
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim();
        if in_block_comment {
            offset += line.len();
            if trimmed.contains("*/") {
                in_block_comment = false;
            }
            continue;
        }
        if in_inner_attr {
            offset += line.len();
            if trimmed.contains(']') {
                in_inner_attr = false;
            }
            continue;
        }
        let is_outer_doc = (trimmed.starts_with("///") && !trimmed.starts_with("////"))
            || (trimmed.starts_with("/**") && !trimmed.starts_with("/**/"));
        if is_outer_doc {
            break;
        }
        if trimmed.is_empty() || trimmed.starts_with("//") {
            offset += line.len();
            continue;
        }
        if trimmed.starts_with("/*") {
            offset += line.len();
            if !trimmed.contains("*/") {
                in_block_comment = true;
            }
            continue;
        }
        if trimmed.starts_with("#![") {
            offset += line.len();
            if !trimmed.contains(']') {
                in_inner_attr = true;
            }
            continue;
        }
        break;
    }
    offset
}

fn rust_import_line(site_path: &str, target_module: &str, helper_name: &str) -> String {
    let (site_crate, _) = split_rust_crate_prefix(site_path);
    let (target_crate, target_subpath) = split_rust_crate_prefix(target_module);
    let root = if site_crate == target_crate {
        "crate".to_owned()
    } else if let Some(crate_dir) = target_crate {
        crate_dir
            .rsplit('/')
            .next()
            .unwrap_or(crate_dir)
            .replace('-', "_")
    } else {
        "crate".to_owned()
    };
    let mod_segments = rust_module_segments(target_subpath);
    if mod_segments.is_empty() {
        format!("use {root}::{helper_name};\n")
    } else {
        format!("use {root}::{}::{helper_name};\n", mod_segments.join("::"))
    }
}

fn split_rust_crate_prefix(path: &str) -> (Option<&str>, &str) {
    if let Some((prefix, rest)) = path.split_once("/src/") {
        return (Some(prefix), rest);
    }
    if let Some(rest) = path.strip_prefix("src/") {
        return (None, rest);
    }
    (None, path)
}

fn rust_module_segments(subpath: &str) -> Vec<&str> {
    let trimmed = subpath
        .strip_suffix("/mod.rs")
        .or_else(|| subpath.strip_suffix(".rs"))
        .unwrap_or(subpath);
    if matches!(trimmed, "lib" | "main" | "") {
        return Vec::new();
    }
    trimmed.split('/').filter(|s| !s.is_empty()).collect()
}

fn relative_module_spec(from_file: &str, to_file: &str) -> String {
    let from_parts: Vec<&str> = from_file.split('/').collect();
    let to_parts: Vec<&str> = to_file.split('/').collect();
    let from_dir = from_parts
        .get(..from_parts.len().saturating_sub(1))
        .unwrap_or(&[]);
    let common = from_dir
        .iter()
        .zip(to_parts.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let ups = from_dir.len().saturating_sub(common);
    let mut out: Vec<String> = (0..ups).map(|_| "..".to_owned()).collect();
    for seg in to_parts.get(common..).unwrap_or(&[]) {
        out.push((*seg).to_owned());
    }
    let joined = out.join("/");
    let without_ext = joined
        .strip_suffix(".tsx")
        .or_else(|| joined.strip_suffix(".ts"))
        .or_else(|| joined.strip_suffix(".luau"))
        .unwrap_or(&joined);
    if without_ext.starts_with('.') {
        without_ext.to_owned()
    } else {
        format!("./{without_ext}")
    }
}
