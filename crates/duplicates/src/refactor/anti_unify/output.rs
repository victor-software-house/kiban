//! Picks output locals, return wraps, and `mut` flags for extracted helpers.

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
    mutation::is_mutated_in_code,
    oracle::{TypeOracle, query_shared_oracle_annotation},
    scope::{OutputExitWrap, extract_enclosing_return_wrapper},
};

const MAX_TUPLE_OUTPUTS: usize = 3;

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
        exit_wrap: OutputExitWrap,
    },
    MultipleLocals {
        canonical_names: Vec<String>,
        site_names: Vec<Vec<String>>,
        annotations: Vec<String>,
        mutated_after: Vec<Vec<BindingMutability>>,
        exit_wrap: OutputExitWrap,
    },
}

/// Picks a single or tuple return for live inner locals, or fails with
/// `LeakingInnerLocal`.
pub(super) fn resolve_output_binding(
    lang: Language,
    sites: &[CloneSite],
    parsed: &ParsedSites<'_>,
    config: &RefactorConfig,
    oracle: Option<&mut dyn TypeOracle>,
) -> Result<OutputBinding, Box<RefactorOutcome>> {
    let surviving_per_site = collect_ordered_surviving_locals(sites, parsed, config);
    if surviving_per_site.iter().all(Vec::is_empty) {
        return Ok(OutputBinding::None);
    }

    try_build_output_binding(lang, sites, parsed, surviving_per_site, oracle).ok_or_else(|| {
        let message = first_leak_message(
            sites,
            &collect_ordered_surviving_locals(sites, parsed, config),
        );
        reject(NotApplicableReason::LeakingInnerLocal, message, 0, 0)
    })
}

fn try_build_output_binding(
    lang: Language,
    sites: &[CloneSite],
    parsed: &ParsedSites<'_>,
    surviving_per_site: Vec<Vec<String>>,
    mut oracle: Option<&mut dyn TypeOracle>,
) -> Option<OutputBinding> {
    let output_count = surviving_per_site.first().map_or(0, Vec::len);
    let uniform_count = (1..=MAX_TUPLE_OUTPUTS).contains(&output_count)
        && surviving_per_site
            .iter()
            .all(|list| list.len() == output_count);
    let exit_wrap = uniform_count
        .then(|| resolve_output_exit_wrap(lang, sites, &parsed.slices))
        .flatten()?;

    let annotations = (0..output_count)
        .map(|slot_idx| {
            let names_at_slot: Vec<String> = surviving_per_site
                .iter()
                .filter_map(|list| list.get(slot_idx).cloned())
                .collect();
            has_consistent_local_slot(&parsed.leaf_streams, &names_at_slot)
                .then(|| {
                    resolve_shared_local_annotation(
                        lang,
                        sites,
                        parsed,
                        &names_at_slot,
                        oracle.as_deref_mut(),
                    )
                })
                .flatten()
        })
        .collect::<Option<Vec<String>>>()?;
    let canonical_names = surviving_per_site.first().cloned()?;

    if output_count == 1 {
        let site_names: Vec<String> = surviving_per_site
            .iter()
            .filter_map(|list| list.first().cloned())
            .collect();
        let mutated_after = compute_slot_mutability(lang, sites, parsed, &site_names);
        Some(OutputBinding::SingleLocal {
            canonical_name: canonical_names.into_iter().next()?,
            site_names,
            annotation: annotations.into_iter().next()?,
            mutated_after,
            exit_wrap,
        })
    } else {
        let mutated_after: Vec<Vec<BindingMutability>> = sites
            .iter()
            .zip(&surviving_per_site)
            .enumerate()
            .map(|(site_idx, (site, names))| {
                names
                    .iter()
                    .map(|name| site_local_mutability(lang, parsed, site_idx, site, name))
                    .collect()
            })
            .collect();
        Some(OutputBinding::MultipleLocals {
            canonical_names,
            site_names: surviving_per_site,
            annotations,
            mutated_after,
            exit_wrap,
        })
    }
}

fn collect_ordered_surviving_locals(
    sites: &[CloneSite],
    parsed: &ParsedSites<'_>,
    config: &RefactorConfig,
) -> Vec<Vec<String>> {
    sites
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
            let mut surviving = if config.prune_dead_writes {
                prune_overridden_outputs(&leaked, &site.post_region_source)
            } else {
                leaked
            };
            if let Some(stream) = parsed.leaf_streams.get(idx) {
                surviving.sort_by_key(|name| {
                    stream
                        .iter()
                        .position(|tok| tok.node_name == "identifier" && tok.text == *name)
                        .unwrap_or(usize::MAX)
                });
            }
            surviving
        })
        .collect()
}

fn first_leak_message(sites: &[CloneSite], surviving_per_site: &[Vec<String>]) -> String {
    sites
        .iter()
        .zip(surviving_per_site)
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
}

fn compute_slot_mutability(
    lang: Language,
    sites: &[CloneSite],
    parsed: &ParsedSites<'_>,
    site_names: &[String],
) -> Vec<BindingMutability> {
    sites
        .iter()
        .zip(site_names)
        .enumerate()
        .map(|(idx, (site, name))| site_local_mutability(lang, parsed, idx, site, name))
        .collect()
}

fn site_local_mutability(
    lang: Language,
    parsed: &ParsedSites<'_>,
    site_idx: usize,
    site: &CloneSite,
    name: &str,
) -> BindingMutability {
    let rust_allows_mut = lang != Language::Rust
        || parsed
            .leaf_streams
            .get(site_idx)
            .is_some_and(|stream| is_rust_binding_declared_mut(stream, name));
    if rust_allows_mut && is_mutated_in_code(lang, name, &site.post_region_source) {
        BindingMutability::Mutable
    } else {
        BindingMutability::Immutable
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
    sites: &[CloneSite],
    parsed: &ParsedSites<'_>,
    site_names: &[String],
    oracle: Option<&mut dyn TypeOracle>,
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
            if let Some(list) = resolved
                && let Some(&first) = list.first()
            {
                return list.iter().all(|&ty| ty == first).then(|| first.to_owned());
            }
            let offsets: Option<Vec<usize>> = sites
                .iter()
                .zip(&parsed.leaf_streams)
                .zip(site_names)
                .map(|((site, stream), name)| {
                    stream
                        .iter()
                        .find(|tok| tok.node_name == "identifier" && tok.text == *name)
                        .map(|tok| site.byte_start + tok.byte_start)
                })
                .collect();
            query_shared_oracle_annotation(oracle, lang, sites, &offsets?)
        }
        Language::Swift | Language::Nix | Language::Bash | Language::Toml | Language::Yaml => None,
    }
}

fn resolve_output_exit_wrap(
    lang: Language,
    sites: &[CloneSite],
    slices: &[&str],
) -> Option<OutputExitWrap> {
    let mut saw_try_op = false;
    let mut saw_err_ctor = false;
    for slice in slices {
        let probe = synthesize_exits(lang, slice, OutputPresence::None);
        if !probe.jump_targets.is_empty() {
            return None;
        }
        match probe.rust_return {
            Some(RustReturnShape::TryOperator) => saw_try_op = true,
            Some(RustReturnShape::Result) => saw_err_ctor = true,
            _ => {}
        }
    }
    match (saw_try_op || saw_err_ctor, lang) {
        (false, _) => Some(OutputExitWrap::Plain),
        (true, Language::Rust) => match extract_enclosing_return_wrapper(lang, sites) {
            OutputExitWrap::Option if !saw_err_ctor => Some(OutputExitWrap::Option),
            res @ OutputExitWrap::Result { .. } => Some(res),
            OutputExitWrap::Option | OutputExitWrap::Plain => Some(OutputExitWrap::Result {
                prefix: "Result".to_owned(),
                error_annotation: Some("Box<dyn std::error::Error>".to_owned()),
            }),
        },
        (true, _) => None,
    }
}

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
