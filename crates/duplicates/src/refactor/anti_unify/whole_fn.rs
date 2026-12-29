//! Finds whole-function clones and trims to the body.

use std::collections::BTreeSet;

use kiban_syntax::{Node, Parser, lang::Language};

use super::{
    CloneSite,
    leaves::{TokenLeaf, is_value_ident_at},
};
use crate::refactor::scope::is_concrete_rust_annotation;

pub(super) struct WholeFnParam {
    pub(super) name: String,
    pub(super) binding: String,
    pub(super) annotation: String,
}

pub(super) struct WholeFnMatch {
    pub(super) narrowed_sites: Vec<CloneSite>,
    pub(super) canonical_params: Vec<WholeFnParam>,
    pub(super) site_param_names: Vec<Vec<String>>,
    pub(super) return_annotation: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PositionalParamLookup {
    Unified(usize),
    Mismatch,
    NotParam,
}

impl WholeFnMatch {
    pub(super) fn lookup_positional_param(
        &self,
        leaf_streams: &[Vec<TokenLeaf>],
        declared_per_site: &[BTreeSet<String>],
        pos: usize,
    ) -> PositionalParamLookup {
        let mut unified_slot: Option<usize> = None;
        let mut saw_param = false;
        let mut saw_non_param = false;
        for (site_idx, stream) in leaf_streams.iter().enumerate() {
            let slot = stream
                .get(pos)
                .filter(|tok| {
                    tok.node_name == "identifier"
                        && is_value_ident_at(stream, pos)
                        && declared_per_site
                            .get(site_idx)
                            .is_none_or(|set| !set.contains(&tok.text))
                })
                .and_then(|tok| {
                    self.site_param_names
                        .get(site_idx)?
                        .iter()
                        .position(|param| param == &tok.text)
                });
            match slot {
                Some(idx) => {
                    saw_param = true;
                    match unified_slot {
                        None => unified_slot = Some(idx),
                        Some(prev) if prev != idx => return PositionalParamLookup::Mismatch,
                        Some(_) => {}
                    }
                }
                None => saw_non_param = true,
            }
        }
        match (saw_param, saw_non_param, unified_slot) {
            (true, false, Some(idx)) => PositionalParamLookup::Unified(idx),
            (true, true, _) => PositionalParamLookup::Mismatch,
            _ => PositionalParamLookup::NotParam,
        }
    }
}

struct ParsedWholeFn {
    narrowed_site: CloneSite,
    params: Vec<WholeFnParam>,
    return_annotation: Option<String>,
}

/// Checks if all `sites` are top-level functions with the same arg types and
/// return type, then trims each site to its body.
pub(super) fn detect_whole_fn_sites(lang: Language, sites: &[CloneSite]) -> Option<WholeFnMatch> {
    if !matches!(
        lang,
        Language::Rust | Language::TypeScript | Language::Tsx | Language::Go
    ) {
        return None;
    }
    let grammar = lang.try_grammar()?;
    let mut parser = Parser::new();
    parser.set_language(&grammar).ok()?;

    let mut parsed = Vec::with_capacity(sites.len());
    for site in sites {
        parsed.push(parse_single_whole_fn(&mut parser, lang, site)?);
    }

    let first = parsed.first()?;
    let return_annotation = first.return_annotation.clone();
    let compatible = parsed.iter().all(|cand| {
        cand.params.len() == first.params.len()
            && cand.return_annotation == first.return_annotation
            && cand
                .params
                .iter()
                .zip(&first.params)
                .all(|(a, b)| a.annotation == b.annotation)
    });
    compatible.then(|| {
        let site_param_names = parsed
            .iter()
            .map(|cand| cand.params.iter().map(|p| p.name.clone()).collect())
            .collect();
        let mut iter = parsed.into_iter();
        let mut narrowed_sites = Vec::with_capacity(sites.len());
        let mut canonical_params = Vec::new();
        if let Some(first_owned) = iter.next() {
            narrowed_sites.push(first_owned.narrowed_site);
            canonical_params = first_owned.params;
        }
        for rest in iter {
            narrowed_sites.push(rest.narrowed_site);
        }
        WholeFnMatch {
            narrowed_sites,
            canonical_params,
            site_param_names,
            return_annotation,
        }
    })
}

fn parse_single_whole_fn(
    parser: &mut Parser,
    lang: Language,
    site: &CloneSite,
) -> Option<ParsedWholeFn> {
    let slice = site.source.get(site.byte_start..site.byte_end)?;
    let (prefix_len, code) = match lang {
        Language::Go => {
            let prefix = "package p\n";
            (prefix.len(), format!("{prefix}{slice}"))
        }
        Language::Rust
        | Language::TypeScript
        | Language::Tsx
        | Language::Luau
        | Language::Swift
        | Language::Python
        | Language::Nix
        | Language::Bash
        | Language::Toml
        | Language::Yaml => (0usize, slice.to_owned()),
    };
    let tree = parser.parse(&code, None)?;
    let root = tree.root_node();
    let fn_node = (!root.has_error())
        .then(|| find_single_top_fn(lang, root))
        .flatten()?;
    let bytes = code.as_bytes();
    let params = extract_whole_fn_params(lang, fn_node, bytes)?;
    let return_annotation = match extract_whole_fn_return(lang, fn_node, bytes) {
        WholeFnReturn::Void => None,
        WholeFnReturn::Typed(ty) => Some(ty),
        WholeFnReturn::Unsupported => return None,
    };
    let (body_start, body_end) =
        extract_body_interior(fn_node, bytes, slice, prefix_len, site.byte_start)?;

    let mut narrowed_site = site.clone();
    narrowed_site.byte_start = body_start;
    narrowed_site.byte_end = body_end;
    narrowed_site.post_region_source.clear();

    Some(ParsedWholeFn {
        narrowed_site,
        params,
        return_annotation,
    })
}

fn find_single_top_fn(lang: Language, root: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = root.walk();
    let mut code_nodes = root.named_children(&mut cursor).filter(|child| {
        !matches!(
            child.kind(),
            "comment" | "line_comment" | "block_comment" | "package_clause"
        )
    });
    let only = code_nodes.next()?;
    let candidate = code_nodes.next().is_none().then_some(only)?;
    let fn_node = match (lang, candidate.kind()) {
        (Language::Rust, "function_item") | (Language::Go, "function_declaration") => {
            Some(candidate)
        }
        (Language::TypeScript | Language::Tsx, "function_declaration") => Some(candidate),
        (Language::TypeScript | Language::Tsx, "export_statement") => candidate
            .child_by_field_name("declaration")
            .filter(|decl| decl.kind() == "function_declaration"),
        _ => None,
    }?;
    let has_generics = fn_node.child_by_field_name("type_parameters").is_some();
    let has_rust_modifiers = lang == Language::Rust && {
        let mut walk = fn_node.walk();
        fn_node
            .named_children(&mut walk)
            .any(|child| child.kind() == "function_modifiers")
    };
    let is_ts_async = matches!(lang, Language::TypeScript | Language::Tsx) && {
        let mut walk = fn_node.walk();
        fn_node
            .children(&mut walk)
            .any(|child| child.kind() == "async")
    };
    (!has_generics && !has_rust_modifiers && !is_ts_async).then_some(fn_node)
}

fn extract_whole_fn_params(
    lang: Language,
    fn_node: Node<'_>,
    source: &[u8],
) -> Option<Vec<WholeFnParam>> {
    let params_node = fn_node.child_by_field_name("parameters")?;
    let params = match lang {
        Language::Rust => extract_rust_params(params_node, source)?,
        Language::TypeScript | Language::Tsx => extract_ts_params(params_node, source)?,
        Language::Go => extract_go_params(params_node, source)?,
        Language::Luau
        | Language::Swift
        | Language::Python
        | Language::Nix
        | Language::Bash
        | Language::Toml
        | Language::Yaml => return None,
    };
    let mut seen = BTreeSet::new();
    params
        .iter()
        .all(|p| seen.insert(p.name.as_str()))
        .then_some(params)
}

fn extract_rust_params(params_node: Node<'_>, source: &[u8]) -> Option<Vec<WholeFnParam>> {
    let mut out = Vec::new();
    let mut cursor = params_node.walk();
    for child in params_node.named_children(&mut cursor) {
        if matches!(child.kind(), "line_comment" | "block_comment") {
            continue;
        }
        let param = (child.kind() == "parameter")
            .then(|| {
                let pat = child.child_by_field_name("pattern")?;
                let ty = child.child_by_field_name("type")?;
                let (name, mut binding) = rust_param_binding(pat, source)?;
                let mut param_cursor = child.walk();
                let has_mut_spec = child
                    .named_children(&mut param_cursor)
                    .any(|part| part.kind() == "mutable_specifier");
                if has_mut_spec && !binding.starts_with("mut ") {
                    binding = format!("mut {name}");
                }
                let ty_text = ty.utf8_text(source).ok()?.trim();
                is_concrete_rust_annotation(ty_text).then(|| WholeFnParam {
                    name,
                    binding,
                    annotation: ty_text.to_owned(),
                })
            })
            .flatten()?;
        out.push(param);
    }
    Some(out)
}

fn rust_param_binding(pat: Node<'_>, source: &[u8]) -> Option<(String, String)> {
    match pat.kind() {
        "identifier" => {
            let text = pat.utf8_text(source).ok()?.trim();
            (!text.is_empty() && text != "_").then(|| (text.to_owned(), text.to_owned()))
        }
        "mut_pattern" => {
            let mut cursor = pat.walk();
            let ident = pat
                .named_children(&mut cursor)
                .find(|child| child.kind() == "identifier")?;
            let text = ident.utf8_text(source).ok()?.trim();
            (!text.is_empty() && text != "_").then(|| (text.to_owned(), format!("mut {text}")))
        }
        _ => None,
    }
}

fn extract_ts_params(params_node: Node<'_>, source: &[u8]) -> Option<Vec<WholeFnParam>> {
    let mut out = Vec::new();
    let mut cursor = params_node.walk();
    for child in params_node.named_children(&mut cursor) {
        if child.kind() == "comment" {
            continue;
        }
        let param = (child.kind() == "required_parameter"
            && child.child_by_field_name("value").is_none())
        .then(|| {
            let pat = child
                .child_by_field_name("pattern")
                .filter(|p| p.kind() == "identifier")?;
            let name = pat
                .utf8_text(source)
                .ok()
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            let annotation = child
                .child_by_field_name("type")
                .and_then(|ty| ty.utf8_text(source).ok())
                .map_or_default(|raw| raw.trim().trim_start_matches(':').trim().to_owned());
            Some(WholeFnParam {
                name: name.to_owned(),
                binding: name.to_owned(),
                annotation,
            })
        })
        .flatten()?;
        out.push(param);
    }
    Some(out)
}

fn extract_go_params(params_node: Node<'_>, source: &[u8]) -> Option<Vec<WholeFnParam>> {
    let mut out = Vec::new();
    let mut cursor = params_node.walk();
    for child in params_node.named_children(&mut cursor) {
        if child.kind() == "comment" {
            continue;
        }
        let decl_params = (child.kind() == "parameter_declaration")
            .then(|| {
                let ty_text = child
                    .child_by_field_name("type")?
                    .utf8_text(source)
                    .ok()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())?;
                let mut field_cursor = child.walk();
                let names: Option<Vec<String>> = child
                    .children_by_field_name("name", &mut field_cursor)
                    .map(|name_node| {
                        name_node
                            .utf8_text(source)
                            .ok()
                            .map(str::trim)
                            .filter(|s| !s.is_empty() && *s != "_")
                            .map(str::to_owned)
                    })
                    .collect();
                let names = names.filter(|list| !list.is_empty())?;
                Some(
                    names
                        .into_iter()
                        .map(|name| WholeFnParam {
                            binding: name.clone(),
                            name,
                            annotation: ty_text.to_owned(),
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .flatten()?;
        out.extend(decl_params);
    }
    Some(out)
}

enum WholeFnReturn {
    Void,
    Typed(String),
    Unsupported,
}

fn extract_whole_fn_return(lang: Language, fn_node: Node<'_>, source: &[u8]) -> WholeFnReturn {
    match lang {
        Language::Rust => {
            fn_node
                .child_by_field_name("return_type")
                .map_or(WholeFnReturn::Void, |ret| {
                    ret.utf8_text(source).map(str::trim).map_or(
                        WholeFnReturn::Unsupported,
                        |text| {
                            if text == "()" {
                                WholeFnReturn::Void
                            } else if is_concrete_rust_annotation(text) {
                                WholeFnReturn::Typed(text.to_owned())
                            } else {
                                WholeFnReturn::Unsupported
                            }
                        },
                    )
                })
        }
        Language::TypeScript | Language::Tsx => {
            fn_node
                .child_by_field_name("return_type")
                .map_or(WholeFnReturn::Void, |ret| {
                    ret.utf8_text(source)
                        .map(|raw| raw.trim().trim_start_matches(':').trim())
                        .map_or(WholeFnReturn::Unsupported, |text| {
                            if text.is_empty() || text == "void" {
                                WholeFnReturn::Void
                            } else {
                                WholeFnReturn::Typed(text.to_owned())
                            }
                        })
                })
        }
        Language::Go => fn_node
            .child_by_field_name("result")
            .map_or(WholeFnReturn::Void, |ret| {
                ret.utf8_text(source)
                    .map(str::trim)
                    .map_or(WholeFnReturn::Unsupported, |text| {
                        if text.is_empty() {
                            WholeFnReturn::Void
                        } else {
                            WholeFnReturn::Typed(text.to_owned())
                        }
                    })
            }),
        Language::Luau
        | Language::Swift
        | Language::Python
        | Language::Nix
        | Language::Bash
        | Language::Toml
        | Language::Yaml => WholeFnReturn::Unsupported,
    }
}

fn extract_body_interior(
    fn_node: Node<'_>,
    code_bytes: &[u8],
    slice: &str,
    prefix_len: usize,
    site_byte_start: usize,
) -> Option<(usize, usize)> {
    let body = fn_node.child_by_field_name("body")?;
    let start = body.start_byte();
    let end = body.end_byte();
    let valid_braces = end >= start + 2
        && code_bytes.get(start) == Some(&b'{')
        && code_bytes.get(end - 1) == Some(&b'}');
    let (inner_rel_start, inner_rel_end) = valid_braces
        .then(|| {
            Some((
                (start + 1).checked_sub(prefix_len)?,
                (end - 1).checked_sub(prefix_len)?,
            ))
        })
        .flatten()?;
    let raw_inner = slice.get(inner_rel_start..inner_rel_end)?;
    let trimmed = raw_inner.trim();
    (!trimmed.is_empty()).then(|| {
        let lead = raw_inner.len().saturating_sub(raw_inner.trim_start().len());
        let abs_start = site_byte_start + inner_rel_start + lead;
        (abs_start, abs_start + trimmed.len())
    })
}
