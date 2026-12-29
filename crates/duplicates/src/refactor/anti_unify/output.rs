//! Resolves one output local and checks later writes.

use kiban_syntax::lang::Language;

use super::{
    CloneSite, NotApplicableReason, RefactorOutcome,
    leaves::{TokenLeaf, mentions_ident},
    parse::ParsedSites,
    reject,
};
use crate::refactor::{
    config::RefactorConfig,
    dataflow::{OutputPresence, RustReturnShape, prune_overridden_outputs, synthesize_exits},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BindingMutability {
    Immutable,
    Mutable,
}

pub(super) enum OutputBinding {
    None,
    WholeFn {
        return_annotation: Option<String>,
    },
    SingleLocal {
        canonical_name: String,
        site_names: Vec<String>,
        annotation: String,
        mutated_after: Vec<BindingMutability>,
    },
}

/// Resolves whether leaking inner locals across `sites` can be returned as a
/// single typed output value, or rejects with `LeakingInnerLocal`.
pub(super) fn resolve_output_binding(
    lang: Language,
    sites: &[CloneSite],
    parsed: &ParsedSites<'_>,
    config: &RefactorConfig,
) -> Result<OutputBinding, Box<RefactorOutcome>> {
    let surviving_per_site: Vec<Vec<String>> = sites
        .iter()
        .enumerate()
        .map(|(idx, site)| {
            let Some(declared) = parsed.declared_per_site.get(idx) else {
                return Vec::new();
            };
            let leaked: Vec<String> = declared
                .iter()
                .filter(|name| mentions_ident(&site.post_region_source, name))
                .cloned()
                .collect();
            if config.prune_dead_writes {
                prune_overridden_outputs(&leaked, &site.post_region_source)
            } else {
                leaked
            }
        })
        .collect();

    if surviving_per_site.iter().all(Vec::is_empty) {
        return Ok(OutputBinding::None);
    }

    let first_leak_msg = || {
        sites
            .iter()
            .zip(&surviving_per_site)
            .find(|(_, surviving)| !surviving.is_empty())
            .map_or_else(
                || "inner locals leak after region".to_owned(),
                |(site, surviving)| {
                    format!(
                        "inner local(s) ({}) leak after region in {}",
                        surviving.join(", "),
                        site.path
                    )
                },
            )
    };

    let site_names: Vec<String> = surviving_per_site
        .iter()
        .map(|surviving| {
            (surviving.len() == 1)
                .then(|| surviving.first().cloned())
                .flatten()
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| {
            reject(
                NotApplicableReason::LeakingInnerLocal,
                first_leak_msg(),
                0,
                0,
            )
        })?;

    let valid_slot = has_consistent_local_slot(&parsed.leaf_streams, &site_names);
    let annotation = valid_slot
        .then(|| resolve_shared_local_annotation(lang, parsed, &site_names))
        .flatten();
    let exits_safe = annotation.is_some() && all_exits_safe_for_output(lang, &parsed.slices);

    match (exits_safe, annotation, site_names.first().cloned()) {
        (true, Some(annotation), Some(canonical_name)) => {
            let mutated_after = sites
                .iter()
                .zip(&site_names)
                .enumerate()
                .map(|(idx, (site, name))| {
                    let rust_allows_mut = lang != Language::Rust
                        || parsed
                            .leaf_streams
                            .get(idx)
                            .is_some_and(|stream| is_rust_binding_declared_mut(stream, name));
                    if rust_allows_mut
                        && is_mutated_after_region(lang, name, &site.post_region_source)
                    {
                        BindingMutability::Mutable
                    } else {
                        BindingMutability::Immutable
                    }
                })
                .collect();
            Ok(OutputBinding::SingleLocal {
                canonical_name,
                site_names,
                annotation,
                mutated_after,
            })
        }
        _ => Err(reject(
            NotApplicableReason::LeakingInnerLocal,
            first_leak_msg(),
            0,
            0,
        )),
    }
}

fn has_consistent_local_slot(leaf_streams: &[Vec<TokenLeaf>], site_names: &[String]) -> bool {
    let positions: Option<Vec<usize>> = leaf_streams
        .iter()
        .zip(site_names)
        .map(|(stream, name)| {
            stream
                .iter()
                .position(|tok| tok.node_name == "identifier" && tok.text == *name)
        })
        .collect();
    positions.is_some_and(|list| {
        list.first()
            .is_some_and(|first| list.iter().all(|pos| pos == first))
    })
}

fn resolve_shared_local_annotation(
    lang: Language,
    parsed: &ParsedSites<'_>,
    site_names: &[String],
) -> Option<String> {
    match lang {
        Language::TypeScript | Language::Tsx | Language::Luau => Some(String::new()),
        Language::Rust | Language::Go => {
            let resolved: Option<Vec<&str>> = parsed
                .local_annotations_per_site
                .iter()
                .zip(site_names)
                .map(|(map, name)| {
                    map.get(name)
                        .map(String::as_str)
                        .filter(|ty| !ty.is_empty())
                })
                .collect();
            let list = resolved?;
            let first = *list.first()?;
            list.iter().all(|&ty| ty == first).then(|| first.to_owned())
        }
        Language::Swift | Language::Nix | Language::Bash | Language::Toml | Language::Yaml => None,
    }
}

fn all_exits_safe_for_output(lang: Language, slices: &[&str]) -> bool {
    slices.iter().all(|slice| {
        let probe = synthesize_exits(lang, slice, OutputPresence::None);
        probe.jump_targets.is_empty()
            && !matches!(
                probe.rust_return,
                Some(RustReturnShape::TryOperator | RustReturnShape::Result)
            )
    })
}

const READ_ONLY_RUST_METHODS: &[&str] = &[
    "len",
    "is_empty",
    "capacity",
    "iter",
    "into_iter",
    "get",
    "first",
    "last",
    "clone",
    "contains",
    "contains_key",
    "as_slice",
    "as_str",
    "as_bytes",
    "as_ref",
    "to_vec",
    "to_owned",
    "to_string",
    "starts_with",
    "ends_with",
    "chars",
    "bytes",
    "lines",
    "split",
    "trim",
    "keys",
    "values",
    "count",
    "max",
    "min",
    "abs",
    "copied",
    "cloned",
    "eq",
    "cmp",
    "hash",
    "fmt",
    "deref",
    "join",
    "concat",
    "binary_search",
    "binary_search_by",
    "binary_search_by_key",
    "windows",
    "chunks",
    "chunks_exact",
    "is_some",
    "is_none",
    "is_ok",
    "is_err",
    "unwrap_or",
    "unwrap_or_else",
    "unwrap_or_default",
];

fn is_rust_binding_declared_mut(stream: &[TokenLeaf], name: &str) -> bool {
    stream.windows(2).any(|pair| {
        matches!(
            pair,
            [prev, cur]
                if prev.node_name == "mutable_specifier"
                    && cur.node_name == "identifier"
                    && cur.text == name
        )
    })
}

fn is_mutated_after_region(lang: Language, var_name: &str, post_region: &str) -> bool {
    let needle = var_name.as_bytes();
    if needle.is_empty() {
        return false;
    }
    let code = post_region
        .lines()
        .map(|raw_line| raw_line.split("//").next().unwrap_or(raw_line))
        .collect::<Vec<_>>()
        .join("\n");
    let bytes = code.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes.get(idx).is_some_and(|&b| is_ident_char(b)) {
            let start = idx;
            while bytes.get(idx).is_some_and(|&b| is_ident_char(b)) {
                idx += 1;
            }
            if bytes.get(start..idx) == Some(needle)
                && (has_preceding_mut_op(lang, bytes, start)
                    || has_following_assign_op(lang, bytes, idx)
                    || (lang == Language::Rust && has_rust_in_place_mutation(bytes, idx)))
            {
                return true;
            }
        } else {
            idx += 1;
        }
    }
    false
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn has_preceding_mut_op(lang: Language, bytes: &[u8], ident_start: usize) -> bool {
    let before = bytes.get(..ident_start).unwrap_or(&[]);
    let trimmed = trim_ascii_end(before);
    match lang {
        Language::Rust => trimmed.strip_suffix(b"mut").is_some_and(|rest| {
            rest.last().is_none_or(|&b| !is_ident_char(b)) && trim_ascii_end(rest).ends_with(b"&")
        }),
        Language::TypeScript | Language::Tsx => {
            trimmed.ends_with(b"++") || trimmed.ends_with(b"--")
        }
        Language::Go
        | Language::Luau
        | Language::Swift
        | Language::Nix
        | Language::Bash
        | Language::Toml
        | Language::Yaml => false,
    }
}

fn has_following_assign_op(lang: Language, bytes: &[u8], ident_end: usize) -> bool {
    let after = trim_ascii_start(bytes.get(ident_end..).unwrap_or(&[]));
    let first = after.first().copied();
    let second = after.get(1).copied();
    let third = after.get(2).copied();
    let plain_assign = first == Some(b'=') && !matches!(second, Some(b'=' | b'>'));
    let compound_assign = matches!(
        (first, second),
        (
            Some(b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^'),
            Some(b'=')
        )
    ) || matches!(
        (first, second, third),
        (Some(b'<'), Some(b'<'), Some(b'=')) | (Some(b'>'), Some(b'>'), Some(b'='))
    );
    let ts_inc_dec = matches!(lang, Language::TypeScript | Language::Tsx)
        && matches!(
            (first, second),
            (Some(b'+'), Some(b'+')) | (Some(b'-'), Some(b'-'))
        );
    plain_assign || compound_assign || ts_inc_dec
}

fn has_rust_in_place_mutation(bytes: &[u8], ident_end: usize) -> bool {
    let mut pos = skip_ascii_ws(bytes, ident_end);
    let mut saw_access = false;
    while let Some(&ch) = bytes.get(pos) {
        match ch {
            b'.' => {
                saw_access = true;
                let member_start = skip_ascii_ws(bytes, pos + 1);
                pos = member_start;
                while bytes.get(pos).is_some_and(|&b| is_ident_char(b)) {
                    pos += 1;
                }
                let member_name = bytes
                    .get(member_start..pos)
                    .and_then(|slice| str::from_utf8(slice).ok())
                    .unwrap_or("");
                pos = skip_ascii_ws(bytes, pos);
                let is_call = bytes
                    .get(pos..)
                    .is_some_and(|tail| tail.starts_with(b"(") || tail.starts_with(b"::<"));
                if is_call {
                    if !READ_ONLY_RUST_METHODS.contains(&member_name) {
                        return true;
                    }
                    break;
                }
            }
            b'[' => {
                saw_access = true;
                let Some(next) = skip_bracket_group(bytes, pos) else {
                    return true;
                };
                pos = skip_ascii_ws(bytes, next);
            }
            _ => break,
        }
    }
    saw_access && has_following_assign_op(Language::Rust, bytes, pos)
}

fn skip_ascii_ws(bytes: &[u8], mut pos: usize) -> usize {
    while bytes.get(pos).is_some_and(u8::is_ascii_whitespace) {
        pos += 1;
    }
    pos
}

fn skip_bracket_group(bytes: &[u8], open_pos: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut pos = open_pos;
    while let Some(&b) = bytes.get(pos) {
        match b {
            b'[' => depth += 1,
            b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(pos + 1);
                }
            }
            _ => {}
        }
        pos += 1;
    }
    None
}

fn trim_ascii_start(mut slice: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = slice.split_first() {
        if first.is_ascii_whitespace() {
            slice = rest;
        } else {
            break;
        }
    }
    slice
}

fn trim_ascii_end(mut slice: &[u8]) -> &[u8] {
    while let Some((&last, rest)) = slice.split_last() {
        if last.is_ascii_whitespace() {
            slice = rest;
        } else {
            break;
        }
    }
    slice
}
