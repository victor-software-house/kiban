//! Finds local names, types, `&mut` captures, and return wraps.

mod bindings;
mod shadow;

use kiban_syntax::{Parser, lang::Language};

use self::bindings::{
    EnclosingScope, extract_enclosing_scope, find_enclosing_fn, has_generic_context,
};
pub(super) use self::bindings::{collect_ast_declared_locals, collect_declared_local_annotations};
use super::{
    anti_unify::{CloneSite, TokenLeaf},
    mutation::{MutationShape, classify_var_mutation, rust_ident_safe_as_mut_ref},
    oracle::{TypeOracle, query_shared_oracle_annotation},
};

/// One free input and its call-site argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ResolvedFreeInput {
    pub(super) name: String,
    pub(super) annotation: String,
    pub(super) call_arg: String,
}

/// Return wrap for extracted helpers that propagate exits with `?`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OutputExitWrap {
    /// Plain return with no `?` exit.
    Plain,
    /// `Option<...>` return.
    Option,
    /// `Result<_, E>` or a single-arg alias like `anyhow::Result<_>`.
    Result {
        /// Wrapper name like `Result` or `anyhow::Result`.
        prefix: String,
        /// Error type for two-arg `Result<T, E>`.
        error_annotation: Option<String>,
    },
}

impl OutputExitWrap {
    pub(super) fn wrap_rust_return_annotation(&self, inner: &str) -> String {
        match self {
            Self::Plain => inner.to_owned(),
            Self::Option => format!("Option<{inner}>"),
            Self::Result {
                prefix,
                error_annotation,
            } => error_annotation.as_ref().map_or_else(
                || format!("{prefix}<{inner}>"),
                |err_ty| format!("{prefix}<{inner}, {err_ty}>"),
            ),
        }
    }

    pub(super) fn wrap_rust_expr(&self, expr: &str) -> String {
        match self {
            Self::Plain => expr.to_owned(),
            Self::Option => format!("Some({expr})"),
            Self::Result {
                prefix: _,
                error_annotation: _,
            } => format!("Ok({expr})"),
        }
    }

    pub(super) const fn needs_try_op(&self) -> bool {
        !matches!(self, Self::Plain)
    }
}

pub(super) fn resolve_free_input_annotations(
    lang: Language,
    sites: &[CloneSite],
    leaf_streams: &[Vec<TokenLeaf>],
    slices: &[&str],
    free_inputs: &[String],
    mut oracle: Option<&mut (dyn TypeOracle + '_)>,
) -> Result<Vec<ResolvedFreeInput>, String> {
    if free_inputs.is_empty() {
        return Ok(Vec::new());
    }
    match lang {
        Language::TypeScript | Language::Tsx | Language::Luau => {
            let canonical_slice = slices.first().copied().unwrap_or("");
            free_inputs
                .iter()
                .map(|name| match classify_var_mutation(lang, name, canonical_slice) {
                    MutationShape::DirectAssign | MutationShape::MutRefBorrow => Err(format!(
                        "free input {name:?} is mutated in the region and cannot be captured by value"
                    )),
                    MutationShape::ReadOnly | MutationShape::MethodOrIndex => {
                        Ok(ResolvedFreeInput {
                            name: name.clone(),
                            annotation: String::new(),
                            call_arg: name.clone(),
                        })
                    }
                })
                .collect()
        }
        Language::Rust
        | Language::Go
        | Language::Swift
        | Language::Python
        | Language::Nix
        | Language::Bash
        | Language::Toml
        | Language::Yaml => {
            let mut parser = init_parser(lang)?;
            let scopes: Vec<EnclosingScope> = sites
                .iter()
                .map(|site| {
                    extract_enclosing_scope(
                        &mut parser,
                        lang,
                        &site.source,
                        site.byte_start,
                        site.byte_end,
                    )
                })
                .collect();
            let canonical_slice = slices.first().copied().unwrap_or("");
            free_inputs
                .iter()
                .map(|name| {
                    let base_ty = resolve_shared_binding_annotation(
                        lang,
                        name,
                        sites,
                        leaf_streams,
                        &scopes,
                        oracle.as_deref_mut(),
                    )?;
                    promote_mut_capture_if_needed(lang, name, base_ty, canonical_slice, &scopes)
                })
                .collect()
        }
    }
}

/// Returns `true` when `ty` carries reference semantics in `lang` so mutating
/// methods or place writes on a value parameter propagate back to the caller.
pub(super) fn is_reference_like_annotation(lang: Language, ty: &str) -> bool {
    match lang {
        Language::Rust => ty.starts_with('&'),
        Language::Go => ty.starts_with('*') || ty.starts_with("[]") || ty.starts_with("map["),
        Language::TypeScript | Language::Tsx | Language::Luau | Language::Python => true,
        Language::Swift | Language::Nix | Language::Bash | Language::Toml | Language::Yaml => false,
    }
}

fn promote_mut_capture_if_needed(
    lang: Language,
    name: &str,
    base_ty: String,
    canonical_slice: &str,
    scopes: &[EnclosingScope],
) -> Result<ResolvedFreeInput, String> {
    let shape = classify_var_mutation(lang, name, canonical_slice);
    match shape {
        MutationShape::ReadOnly => Ok(ResolvedFreeInput {
            name: name.to_owned(),
            annotation: base_ty,
            call_arg: name.to_owned(),
        }),
        MutationShape::MethodOrIndex if is_reference_like_annotation(lang, &base_ty) => {
            Ok(ResolvedFreeInput {
                name: name.to_owned(),
                annotation: base_ty,
                call_arg: name.to_owned(),
            })
        }
        MutationShape::MethodOrIndex if lang == Language::Rust && !base_ty.starts_with('&') => {
            let all_mut_in_caller = scopes
                .iter()
                .all(|scope| scope.mutable_bindings.contains(name));
            if all_mut_in_caller && rust_ident_safe_as_mut_ref(name, canonical_slice) {
                Ok(ResolvedFreeInput {
                    name: name.to_owned(),
                    annotation: format!("&mut {base_ty}"),
                    call_arg: format!("&mut {name}"),
                })
            } else {
                Err(format!(
                    "free input {name:?} is mutated in the region and cannot be promoted to &mut"
                ))
            }
        }
        MutationShape::MethodOrIndex
        | MutationShape::MutRefBorrow
        | MutationShape::DirectAssign => Err(format!(
            "free input {name:?} is mutated in the region and cannot be captured by value"
        )),
    }
}

fn init_parser(lang: Language) -> Result<Parser, String> {
    let mut parser = Parser::new();
    let grammar = lang
        .try_grammar()
        .ok_or_else(|| format!("grammar unavailable for {lang:?}"))?;
    parser
        .set_language(&grammar)
        .map_err(|err| format!("grammar unavailable for {lang:?}: {err}"))?;
    Ok(parser)
}

fn resolve_shared_binding_annotation(
    lang: Language,
    name: &str,
    sites: &[CloneSite],
    leaf_streams: &[Vec<TokenLeaf>],
    scopes: &[EnclosingScope],
    oracle: Option<&mut (dyn TypeOracle + '_)>,
) -> Result<String, String> {
    let syntax_types: Option<Vec<&str>> = scopes
        .iter()
        .map(|scope| scope.annotations.get(name).map(String::as_str))
        .collect();
    if let Some(types) = syntax_types
        && let Some(&first_ty) = types.first()
    {
        return if types.iter().all(|&ty| ty == first_ty) {
            Ok(first_ty.to_owned())
        } else {
            Err(format!(
                "free input {name:?} has differing parameter annotations across sites"
            ))
        };
    }

    let offsets: Option<Vec<usize>> = sites
        .iter()
        .zip(leaf_streams)
        .map(|(site, stream)| {
            stream
                .iter()
                .find(|tok| tok.node_name == "identifier" && tok.text == name)
                .map(|tok| site.byte_start + tok.byte_start)
        })
        .collect();
    offsets
        .as_deref()
        .and_then(|pos| query_shared_oracle_annotation(oracle, lang, sites, pos))
        .ok_or_else(|| {
            format!("cannot prove parameter annotation for free input {name:?} in {lang:?}")
        })
}

/// Returns `true` when any site sits inside a generic function, impl, or trait.
pub(super) fn any_site_in_generic_context(lang: Language, sites: &[CloneSite]) -> bool {
    let Ok(mut parser) = init_parser(lang) else {
        return false;
    };
    sites.iter().any(|site| {
        parser
            .parse(&site.source, None)
            .and_then(|tree| {
                find_enclosing_fn(
                    tree.root_node()
                        .descendant_for_byte_range(site.byte_start, site.byte_end),
                )
                .map(has_generic_context)
            })
            .unwrap_or(false)
    })
}

/// Finds a shared `Result` or `Option` return wrap across Rust sites.
pub(super) fn extract_enclosing_return_wrapper(
    lang: Language,
    sites: &[CloneSite],
) -> OutputExitWrap {
    let Some(mut parser) = (lang == Language::Rust)
        .then(|| init_parser(lang).ok())
        .flatten()
    else {
        return OutputExitWrap::Plain;
    };
    let parsed_wrappers: Option<Vec<OutputExitWrap>> = sites
        .iter()
        .map(|site| extract_site_return_wrapper(&mut parser, site))
        .collect();
    parsed_wrappers
        .and_then(|wrappers| {
            let first = wrappers.first()?;
            wrappers.iter().all(|w| w == first).then(|| first.clone())
        })
        .unwrap_or(OutputExitWrap::Plain)
}

fn extract_site_return_wrapper(parser: &mut Parser, site: &CloneSite) -> Option<OutputExitWrap> {
    let tree = parser.parse(&site.source, None)?;
    let fn_node = find_enclosing_fn(
        tree.root_node()
            .descendant_for_byte_range(site.byte_start, site.byte_end),
    )?;
    if has_generic_context(fn_node) {
        return None;
    }
    let ret_text = fn_node
        .child_by_field_name("return_type")?
        .utf8_text(site.source.as_bytes())
        .ok()?
        .trim();
    Some(parse_rust_fallible_wrapper(ret_text))
}

fn parse_rust_fallible_wrapper(ret_text: &str) -> OutputExitWrap {
    let Some((head, inner)) = split_outer_generics(ret_text) else {
        return OutputExitWrap::Plain;
    };
    match head.rsplit("::").next().unwrap_or(head).trim() {
        "Option" => OutputExitWrap::Option,
        "Result" => {
            let args = split_top_level_commas(inner);
            let error_annotation = args
                .get(1)
                .map(|e| e.trim())
                .filter(|e| is_concrete_rust_annotation(e))
                .map(str::to_owned);
            if args.len() == 1 || error_annotation.is_some() {
                OutputExitWrap::Result {
                    prefix: head.trim().to_owned(),
                    error_annotation,
                }
            } else {
                OutputExitWrap::Plain
            }
        }
        _ => OutputExitWrap::Plain,
    }
}

fn split_outer_generics(ty: &str) -> Option<(&str, &str)> {
    let open = ty.find('<')?;
    let trimmed = ty.trim_end();
    if !trimmed.ends_with('>') {
        return None;
    }
    let head = ty.get(..open)?;
    let inner = trimmed.get(open + 1..trimmed.len() - 1)?;
    Some((head, inner))
}

fn split_top_level_commas(inner: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, b) in inner.bytes().enumerate() {
        match b {
            b'<' | b'(' | b'[' | b'{' => depth += 1,
            b'>' | b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                if let Some(chunk) = inner.get(start..idx) {
                    parts.push(chunk);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    if let Some(tail) = inner.get(start..) {
        parts.push(tail);
    }
    parts
}

pub(super) fn is_concrete_rust_annotation(ty: &str) -> bool {
    !ty.is_empty()
        && !ty.contains('\'')
        && !ty.contains("impl ")
        && !ty.contains("Self")
        && !ty
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|tok| tok == "_")
}
