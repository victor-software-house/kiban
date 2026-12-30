//! Leaf matching and type checks for helper synthesis.

use std::collections::{BTreeMap, BTreeSet};

use kiban_syntax::lang::Language;

use super::{
    CloneSite, NotApplicableReason, RefactorOutcome, TokenLeaf,
    leaves::{infer_divergence_annotation, is_parameterizable_at},
    reject,
    whole_fn::{PositionalParamLookup, WholeFnMatch},
};
use crate::refactor::{
    mutation::{MutationShape, classify_var_mutation},
    oracle::{TypeOracle, query_shared_oracle_annotation},
    render::{RenderedBody, synthesize_body_source},
    scope::is_reference_like_annotation,
};

pub(in crate::refactor) struct AntiUnifyResult {
    pub(in crate::refactor) param_tuples: Vec<Vec<String>>,
    pub(in crate::refactor) param_annotations: Vec<String>,
    pub(in crate::refactor) bound_positions: BTreeSet<usize>,
    pub(in crate::refactor) body: RenderedBody,
}

#[expect(
    clippy::too_many_arguments,
    reason = "anti-unification receives canonical slice, leaf streams, scopes, whole-fn match, and optional type oracle"
)]
pub(super) fn anti_unify_leaves(
    lang: Language,
    sites: &[CloneSite],
    canonical_slice: &str,
    canonical_indent: &str,
    leaf_streams: &[Vec<TokenLeaf>],
    declared_per_site: &[BTreeSet<String>],
    multiline_literals: &[(usize, usize)],
    whole_fn: Option<&WholeFnMatch>,
    mut oracle: Option<&mut (dyn TypeOracle + '_)>,
) -> Result<AntiUnifyResult, Box<RefactorOutcome>> {
    let base_leaves = leaf_streams.first().ok_or_else(|| {
        reject(
            NotApplicableReason::TooFewSites,
            "missing leaves".to_owned(),
            0,
            0,
        )
    })?;
    let mut param_tuples: Vec<Vec<String>> = Vec::new();
    let mut param_annotations: Vec<String> = Vec::new();
    let mut bound_positions: BTreeSet<usize> = BTreeSet::new();
    let mut tuple_to_param: BTreeMap<Vec<String>, String> = BTreeMap::new();
    let mut replacements: Vec<(usize, usize, String)> = Vec::new();

    for (pos, first_tok) in base_leaves.iter().enumerate() {
        let param_lookup = whole_fn.map_or(PositionalParamLookup::NotParam, |wf| {
            wf.lookup_positional_param(leaf_streams, declared_per_site, pos)
        });
        if let PositionalParamLookup::Unified(slot) = param_lookup
            && let Some(canon) = whole_fn.and_then(|wf| wf.canonical_params.get(slot))
        {
            bound_positions.insert(pos);
            if canon.name != first_tok.text {
                replacements.push((first_tok.byte_start, first_tok.byte_end, canon.name.clone()));
            }
            continue;
        }
        let texts: Vec<String> = leaf_streams
            .iter()
            .filter_map(|stream| stream.get(pos).map(|tok| tok.text.clone()))
            .collect();
        if param_lookup == PositionalParamLookup::NotParam
            && texts.iter().all(|t| t == &first_tok.text)
        {
            continue;
        }
        let is_internal_local = texts.iter().enumerate().all(|(site_idx, name)| {
            declared_per_site
                .get(site_idx)
                .is_some_and(|set| set.contains(name))
        });
        if is_internal_local {
            continue;
        }
        let inferred_ty = resolve_divergence_leaf(
            lang,
            sites,
            leaf_streams,
            first_tok,
            pos,
            oracle.as_deref_mut(),
        )?;
        bound_positions.insert(pos);
        let param_name = tuple_to_param
            .entry(texts.clone())
            .or_insert_with(|| {
                let name = format!("p{}", param_tuples.len());
                param_tuples.push(texts);
                param_annotations.push(inferred_ty);
                name
            })
            .clone();
        if param_name != first_tok.text {
            let is_word = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
            let bytes = canonical_slice.as_bytes();
            let before = first_tok
                .byte_start
                .checked_sub(1)
                .and_then(|idx| bytes.get(idx))
                .is_some_and(is_word);
            let after = bytes.get(first_tok.byte_end).is_some_and(is_word);
            let lead = if before { " " } else { "" };
            let trail = if after { " " } else { "" };
            replacements.push((
                first_tok.byte_start,
                first_tok.byte_end,
                format!("{lead}{param_name}{trail}"),
            ));
        }
    }

    let body = synthesize_body_source(
        canonical_slice,
        canonical_indent,
        &replacements,
        multiline_literals,
    );
    Ok(AntiUnifyResult {
        param_tuples,
        param_annotations,
        bound_positions,
        body,
    })
}

fn resolve_divergence_leaf(
    lang: Language,
    sites: &[CloneSite],
    leaf_streams: &[Vec<TokenLeaf>],
    first_tok: &TokenLeaf,
    pos: usize,
    oracle: Option<&mut (dyn TypeOracle + '_)>,
) -> Result<String, Box<RefactorOutcome>> {
    if !leaf_streams
        .iter()
        .all(|stream| is_parameterizable_at(stream, pos))
    {
        return Err(reject(
            NotApplicableReason::IncompatibleStructure,
            format!(
                "incompatible syntax token {:?} at leaf position {pos}",
                first_tok.text
            ),
            0,
            0,
        ));
    }
    let annotation = infer_divergence_annotation(lang, leaf_streams, pos)
        .or_else(|| {
            let offsets: Option<Vec<usize>> = sites
                .iter()
                .zip(leaf_streams)
                .map(|(site, stream)| stream.get(pos).map(|tok| site.byte_start + tok.byte_start))
                .collect();
            query_shared_oracle_annotation(oracle, lang, sites, &offsets?)
        })
        .ok_or_else(|| {
            reject(
                NotApplicableReason::IncompatibleStructure,
                format!(
                    "cannot prove concrete parameter annotation for {:?} in {lang:?}",
                    first_tok.text
                ),
                0,
                0,
            )
        })?;
    let worst_mutation = sites
        .iter()
        .zip(leaf_streams)
        .filter_map(|(site, stream)| {
            let tok = stream.get(pos)?;
            if tok.node_name != "identifier" {
                return None;
            }
            let slice = site.source.get(site.byte_range())?;
            Some(classify_var_mutation(lang, &tok.text, slice))
        })
        .fold(MutationShape::ReadOnly, Ord::max);
    let rejects_mutation = match worst_mutation {
        MutationShape::ReadOnly => false,
        MutationShape::MethodOrIndex => !is_reference_like_annotation(lang, &annotation),
        MutationShape::MutRefBorrow | MutationShape::DirectAssign => true,
    };
    (!rejects_mutation).then_some(annotation).ok_or_else(|| {
        reject(
            NotApplicableReason::IncompatibleStructure,
            format!(
                "divergent identifier {:?} is mutated and cannot be passed by value",
                first_tok.text
            ),
            0,
            0,
        )
    })
}
