//! Renders shared functions, call sites, and cross-file imports.

mod body;
mod imports;

use kiban_syntax::lang::Language;

pub(super) use self::{
    body::{RenderedBody, leading_line_indent, synthesize_body_source},
    imports::{cross_file_import_line, import_insert_offset, import_trailing_separator},
};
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

pub(super) enum ExtractedReturn<'a> {
    None,
    WholeFn {
        return_annotation: Option<&'a str>,
    },
    SingleLocal {
        canonical_local: &'a str,
        annotation: &'a str,
    },
}

pub(super) enum CallSiteBinding<'a> {
    Statement,
    ForwardReturn,
    ForwardVoid,
    BindImmutable(&'a str),
    BindMutable(&'a str),
}

pub(super) fn render_shared_fn(
    lang: Language,
    name: &str,
    params: &[(String, String)],
    body: &RenderedBody,
    exit: &ExitPlan,
    return_spec: &ExtractedReturn<'_>,
) -> String {
    match lang {
        Language::Rust => render_rust_shared_fn(name, params, body, exit, return_spec),
        Language::TypeScript | Language::Tsx => {
            render_ts_shared_fn(name, params, body, return_spec)
        }
        Language::Go => render_go_shared_fn(name, params, body, return_spec),
        Language::Luau => render_luau_shared_fn(name, params, body, return_spec),
        Language::Swift | Language::Nix | Language::Bash | Language::Toml | Language::Yaml => {
            String::new()
        }
    }
}

fn indent_body(body: &RenderedBody, indent: &str) -> String {
    body.lines
        .iter()
        .map(|line| {
            if line.raw_continuation || line.text.is_empty() {
                line.text.clone()
            } else {
                format!("{indent}{}", line.text)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_rust_shared_fn(
    name: &str,
    params: &[(String, String)],
    body: &RenderedBody,
    exit: &ExitPlan,
    return_spec: &ExtractedReturn<'_>,
) -> String {
    let typed_params = params
        .iter()
        .map(|(p, ty)| format!("{p}: {ty}"))
        .collect::<Vec<_>>()
        .join(", ");
    let indented = indent_body(body, "    ");
    match return_spec {
        ExtractedReturn::None => {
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
            [header, indented, "}".to_owned()].join("\n")
        }
        ExtractedReturn::WholeFn { return_annotation } => {
            let ret = return_annotation.map_or_else(String::new, |ty| format!(" -> {ty}"));
            let header = format!("pub fn {name}({typed_params}){ret} {{");
            [header, indented, "}".to_owned()].join("\n")
        }
        ExtractedReturn::SingleLocal {
            canonical_local,
            annotation,
        } => {
            let header = format!("pub fn {name}({typed_params}) -> {annotation} {{");
            [
                header,
                indented,
                format!("    {canonical_local}"),
                "}".to_owned(),
            ]
            .join("\n")
        }
    }
}

fn render_ts_shared_fn(
    name: &str,
    params: &[(String, String)],
    body: &RenderedBody,
    return_spec: &ExtractedReturn<'_>,
) -> String {
    let typed_params = params
        .iter()
        .map(
            |(p, ty)| {
                if ty.is_empty() { p.clone() } else { format!("{p}: {ty}") }
            },
        )
        .collect::<Vec<_>>()
        .join(", ");
    let indented = indent_body(body, "  ");
    match return_spec {
        ExtractedReturn::None => {
            let header = format!("export function {name}({typed_params}) {{");
            [header, indented, "}".to_owned()].join("\n")
        }
        ExtractedReturn::WholeFn { return_annotation } => {
            let ret = return_annotation.map_or_else(String::new, |ty| format!(": {ty}"));
            let header = format!("export function {name}({typed_params}){ret} {{");
            [header, indented, "}".to_owned()].join("\n")
        }
        ExtractedReturn::SingleLocal {
            canonical_local,
            annotation: _,
        } => {
            let header = format!("export function {name}({typed_params}) {{");
            [
                header,
                indented,
                format!("  return {canonical_local};"),
                "}".to_owned(),
            ]
            .join("\n")
        }
    }
}

fn render_go_shared_fn(
    name: &str,
    params: &[(String, String)],
    body: &RenderedBody,
    return_spec: &ExtractedReturn<'_>,
) -> String {
    let typed_params = params
        .iter()
        .map(|(p, ty)| format!("{p} {ty}"))
        .collect::<Vec<_>>()
        .join(", ");
    let indented = indent_body(body, "\t");
    match return_spec {
        ExtractedReturn::None => {
            let header = format!("func {name}({typed_params}) {{");
            [header, indented, "}".to_owned()].join("\n")
        }
        ExtractedReturn::WholeFn { return_annotation } => {
            let ret = return_annotation.map_or_else(String::new, |ty| format!(" {ty}"));
            let header = format!("func {name}({typed_params}){ret} {{");
            [header, indented, "}".to_owned()].join("\n")
        }
        ExtractedReturn::SingleLocal {
            canonical_local,
            annotation,
        } => {
            let header = format!("func {name}({typed_params}) {annotation} {{");
            [
                header,
                indented,
                format!("\treturn {canonical_local}"),
                "}".to_owned(),
            ]
            .join("\n")
        }
    }
}

fn render_luau_shared_fn(
    name: &str,
    params: &[(String, String)],
    body: &RenderedBody,
    return_spec: &ExtractedReturn<'_>,
) -> String {
    let typed_params = params
        .iter()
        .map(|(p, _)| p.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let header = format!("local function {name}({typed_params})");
    let indented = indent_body(body, "  ");
    match return_spec {
        ExtractedReturn::SingleLocal {
            canonical_local,
            annotation: _,
        } => [
            header,
            indented,
            format!("  return {canonical_local}"),
            "end".to_owned(),
        ]
        .join("\n"),
        ExtractedReturn::None
        | ExtractedReturn::WholeFn {
            return_annotation: _,
        } => [header, indented, "end".to_owned()].join("\n"),
    }
}

pub(super) fn render_call_site(
    lang: Language,
    name: &str,
    args: &[String],
    exit: &ExitPlan,
    binding: &CallSiteBinding<'_>,
) -> String {
    let joined = args.join(", ");
    match binding {
        CallSiteBinding::Statement => match lang {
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
        },
        CallSiteBinding::ForwardReturn => match lang {
            Language::Rust => format!("{name}({joined})"),
            Language::TypeScript | Language::Tsx => format!("return {name}({joined});"),
            Language::Go | Language::Luau => format!("return {name}({joined})"),
            Language::Swift | Language::Nix | Language::Bash | Language::Toml | Language::Yaml => {
                format!("{name}({joined})")
            }
        },
        CallSiteBinding::ForwardVoid => match lang {
            Language::Rust | Language::TypeScript | Language::Tsx => format!("{name}({joined});"),
            Language::Go
            | Language::Swift
            | Language::Luau
            | Language::Nix
            | Language::Bash
            | Language::Toml
            | Language::Yaml => format!("{name}({joined})"),
        },
        CallSiteBinding::BindImmutable(var) => match lang {
            Language::Rust => format!("let {var} = {name}({joined});"),
            Language::TypeScript | Language::Tsx => format!("const {var} = {name}({joined});"),
            Language::Go => format!("{var} := {name}({joined})"),
            Language::Luau => format!("local {var} = {name}({joined})"),
            Language::Swift | Language::Nix | Language::Bash | Language::Toml | Language::Yaml => {
                format!("{name}({joined})")
            }
        },
        CallSiteBinding::BindMutable(var) => match lang {
            Language::Rust => format!("let mut {var} = {name}({joined});"),
            Language::TypeScript | Language::Tsx => format!("let {var} = {name}({joined});"),
            Language::Go => format!("{var} := {name}({joined})"),
            Language::Luau => format!("local {var} = {name}({joined})"),
            Language::Swift | Language::Nix | Language::Bash | Language::Toml | Language::Yaml => {
                format!("{name}({joined})")
            }
        },
    }
}
