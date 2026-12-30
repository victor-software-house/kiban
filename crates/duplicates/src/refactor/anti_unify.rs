//! Syntax-tree matcher, gain checks, placement, and [`EditPlan`] output.

mod leaves;
mod output;
mod parse;
mod plan;
#[cfg(test)]
mod tests;
mod whole_fn;

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use kiban_core::{error::KibanError, plan::EditPlan};
use kiban_syntax::lang::Language;
use serde::{Deserialize, Serialize};

pub(super) use self::{leaves::TokenLeaf, output::BindingMutability};
use self::{
    leaves::{
        collect_free_inputs, infer_divergence_annotation, is_parameterizable_at, usize_to_f64,
    },
    output::{OutputBinding, resolve_output_binding},
    parse::extract_and_parse_sites,
    plan::{RefactorPlanInputs, build_refactor_edit_plan, pick_placement},
    whole_fn::{PositionalParamLookup, WholeFnMatch, detect_whole_fn_sites},
};
use super::{
    config::RefactorConfig,
    dataflow::{ExitPlan, OutputPresence, synthesize_exits},
    mutation::{MutationShape, classify_var_mutation},
    oracle::{TypeOracle, query_shared_oracle_annotation},
    render::{
        RenderedBody, leading_line_indent, supports_helper_synthesis, synthesize_body_source,
    },
    scope::{
        any_site_in_generic_context, is_reference_like_annotation, resolve_free_input_annotations,
    },
};

/// One clone site fed into [`plan_extract_refactor`].
#[derive(Debug, Clone)]
pub struct CloneSite {
    /// File path in the repo.
    pub path: String,
    /// Source language.
    pub lang: Language,
    /// Full file text.
    pub source: String,
    /// Start byte offset of the shared block.
    pub byte_start: usize,
    /// End byte offset of the shared block.
    pub byte_end: usize,
    /// Trailing source in the outer block for dead-write checks.
    pub post_region_source: String,
}

impl CloneSite {
    /// Returns the half-open byte range of this clone site in `source`.
    #[must_use]
    pub const fn byte_range(&self) -> Range<usize> {
        self.byte_start..self.byte_end
    }
}

/// Target module choice for placing the shared helper.
#[derive(Debug, Clone)]
pub struct PlacementCandidate {
    /// Target file path in the repo.
    pub path: String,
    /// Caller count (fan-in).
    pub fan_in: usize,
    /// True when this choice creates a cycle.
    pub introduces_cycle: bool,
}

/// Reason a clone group cannot be extracted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotApplicableReason {
    /// Fewer than two sites given.
    TooFewSites,
    /// Site trees do not match in shape.
    IncompatibleStructure,
    /// Syntax error blocked strict matching.
    SyntaxError,
    /// Inner local leaks after the block with no safe return.
    LeakingInnerLocal,
    /// Total params exceed `max_total_params`.
    TooManyParameters,
    /// Varying params exceed `max_divergence_params`.
    TooManyDivergences,
    /// Leaf-ratio gate rejected the extraction.
    LowRoi,
}

/// Output of [`plan_extract_refactor`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefactorOutcome {
    /// True when a safe [`EditPlan`] was generated.
    pub applicable: bool,
    /// Structured reason when `applicable == false`.
    pub not_applicable_reason: Option<NotApplicableReason>,
    /// Human-readable reason or summary message.
    pub message: String,
    /// Selected destination file for the extracted function.
    pub target_module: Option<String>,
    /// Parameter count on the synthesized function.
    pub total_params: usize,
    /// Divergence parameter count bound across sites.
    pub divergence_params: usize,
    /// Synthesized exit plan.
    pub exit_plan: Option<ExitPlan>,
    /// Generated pure [`EditPlan`] (when `applicable == true`).
    pub edit_plan: Option<EditPlan>,
}

enum ExtractFailure {
    Rejected(Box<RefactorOutcome>),
    Error(KibanError),
}

impl From<Box<RefactorOutcome>> for ExtractFailure {
    fn from(outcome: Box<RefactorOutcome>) -> Self {
        Self::Rejected(outcome)
    }
}

impl From<KibanError> for ExtractFailure {
    fn from(err: KibanError) -> Self {
        Self::Error(err)
    }
}

/// Builds a shared helper across `sites`, checks caps from `config`, picks a
/// safe module, and returns a pure [`EditPlan`].
///
/// # Errors
///
/// Returns [`KibanError`] if `EditPlan` construction fails on byte spans.
pub fn plan_extract_refactor(
    helper_name: &str,
    sites: &[CloneSite],
    placements: &[PlacementCandidate],
    config: &RefactorConfig,
) -> Result<RefactorOutcome, KibanError> {
    plan_extract_refactor_with_oracle(helper_name, sites, placements, config, None)
}

/// Builds a shared helper across `sites` using an optional [`TypeOracle`] when
/// syntax-only annotations cannot prove a concrete type.
///
/// # Errors
///
/// Returns [`KibanError`] if `EditPlan` construction fails on byte spans.
pub fn plan_extract_refactor_with_oracle(
    helper_name: &str,
    sites: &[CloneSite],
    placements: &[PlacementCandidate],
    config: &RefactorConfig,
    oracle: Option<&mut (dyn TypeOracle + '_)>,
) -> Result<RefactorOutcome, KibanError> {
    match try_plan_extract_refactor(helper_name, sites, placements, config, oracle) {
        Ok(outcome) => Ok(outcome),
        Err(ExtractFailure::Rejected(outcome)) => Ok(*outcome),
        Err(ExtractFailure::Error(err)) => Err(err),
    }
}

fn validate_sites_lang(sites: &[CloneSite]) -> Result<Language, Box<RefactorOutcome>> {
    match sites {
        [first, _, ..] if supports_helper_synthesis(first.lang) => Ok(first.lang),
        [first, _, ..] => Err(reject(
            NotApplicableReason::IncompatibleStructure,
            format!("helper synthesis is not implemented for {:?}", first.lang),
            0,
            0,
        )),
        _ => Err(reject(
            NotApplicableReason::TooFewSites,
            "need at least two clone sites to extract a shared function".to_owned(),
            0,
            0,
        )),
    }
}

fn try_plan_extract_refactor(
    helper_name: &str,
    sites: &[CloneSite],
    placements: &[PlacementCandidate],
    config: &RefactorConfig,
    oracle: Option<&mut (dyn TypeOracle + '_)>,
) -> Result<RefactorOutcome, ExtractFailure> {
    let lang = validate_sites_lang(sites)?;
    let whole_fn = detect_whole_fn_sites(lang, sites);
    let effective_sites = whole_fn
        .as_ref()
        .map_or(sites, |wf| wf.narrowed_sites.as_slice());
    let mut oracle = oracle.filter(|_| {
        !(matches!(lang, Language::Rust | Language::Go)
            && any_site_in_generic_context(lang, effective_sites))
    });

    let parsed = extract_and_parse_sites(lang, effective_sites, config)?;
    let output_binding = match &whole_fn {
        Some(wf) => OutputBinding::WholeFn {
            return_annotation: wf.return_annotation.clone(),
        },
        None => resolve_output_binding(
            lang,
            effective_sites,
            &parsed,
            config,
            oracle.as_deref_mut(),
        )?,
    };
    let canonical_slice = parsed.slices.first().copied().unwrap_or("");
    let canonical_indent = effective_sites.first().map_or("", |site| {
        leading_line_indent(&site.source, site.byte_start)
    });
    let unified = anti_unify_leaves(
        lang,
        effective_sites,
        canonical_slice,
        canonical_indent,
        &parsed.leaf_streams,
        &parsed.declared_per_site,
        &parsed.canonical_multiline_literals,
        whole_fn.as_ref(),
        oracle.as_deref_mut(),
    )?;

    let divergence_params = unified.param_tuples.len();
    let free_inputs = collect_free_inputs(
        &parsed.leaf_streams,
        &parsed.declared_per_site,
        &unified.bound_positions,
    );
    let whole_fn_param_count = whole_fn.as_ref().map_or(0, |wf| wf.canonical_params.len());
    let total_params = whole_fn_param_count + divergence_params + free_inputs.len();
    let typed_free_inputs = resolve_free_input_annotations(
        lang,
        effective_sites,
        &parsed.leaf_streams,
        &parsed.slices,
        &free_inputs,
        oracle,
    )
    .map_err(|reason| {
        reject(
            NotApplicableReason::IncompatibleStructure,
            reason,
            total_params,
            divergence_params,
        )
    })?;
    let body_leaves = parsed.leaf_streams.first().map_or(0, Vec::len);
    check_caps_and_roi(total_params, divergence_params, body_leaves, config)?;

    let output_presence = select_output_presence(&output_binding);
    let exit_plan = synthesize_exits(
        lang,
        parsed.slices.first().copied().unwrap_or(""),
        output_presence,
    );
    let target_module = pick_placement(effective_sites, placements);
    let plan_inputs = RefactorPlanInputs {
        helper_name,
        lang,
        sites: effective_sites,
        typed_free_inputs: &typed_free_inputs,
        unified: &unified,
        whole_fn: whole_fn.as_ref(),
        output_binding: &output_binding,
        exit_plan: &exit_plan,
        target_module: &target_module,
    };
    let patch_plan = build_refactor_edit_plan(&plan_inputs)?.map_err(|reason| {
        reject(
            NotApplicableReason::IncompatibleStructure,
            reason,
            total_params,
            divergence_params,
        )
    })?;

    Ok(RefactorOutcome {
        applicable: true,
        not_applicable_reason: None,
        message: format!("ready to extract `{helper_name}` into {target_module}"),
        target_module: Some(target_module),
        total_params,
        divergence_params,
        exit_plan: Some(exit_plan),
        edit_plan: Some(patch_plan),
    })
}

pub(super) struct AntiUnifyResult {
    pub(super) param_tuples: Vec<Vec<String>>,
    pub(super) param_annotations: Vec<String>,
    pub(super) bound_positions: BTreeSet<usize>,
    pub(super) body: RenderedBody,
}

#[expect(
    clippy::too_many_arguments,
    reason = "anti-unification receives canonical slice, leaf streams, scopes, whole-fn match, and optional type oracle"
)]
fn anti_unify_leaves(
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

const fn select_output_presence(output_binding: &OutputBinding) -> OutputPresence {
    match output_binding {
        OutputBinding::WholeFn {
            return_annotation: Some(_),
        }
        | OutputBinding::SingleLocal {
            canonical_name: _,
            site_names: _,
            annotation: _,
            mutated_after: _,
            exit_wrap: _,
        }
        | OutputBinding::MultipleLocals {
            canonical_names: _,
            site_names: _,
            annotations: _,
            mutated_after: _,
            exit_wrap: _,
        } => OutputPresence::Produced,
        OutputBinding::None
        | OutputBinding::WholeFn {
            return_annotation: None,
        } => OutputPresence::None,
    }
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

fn check_caps_and_roi(
    total_params: usize,
    divergence_params: usize,
    body_leaves: usize,
    config: &RefactorConfig,
) -> Result<(), Box<RefactorOutcome>> {
    let call_leaves = 1 + total_params;
    let call_weighted = config.roi_multiplier * usize_to_f64(call_leaves);
    match (
        divergence_params > config.max_divergence_params,
        total_params > config.max_total_params,
        call_weighted >= usize_to_f64(body_leaves),
    ) {
        (true, _, _) => Err(reject(
            NotApplicableReason::TooManyDivergences,
            format!(
                "clone requires {divergence_params} divergence params above cap {}",
                config.max_divergence_params
            ),
            total_params,
            divergence_params,
        )),
        (false, true, _) => Err(reject(
            NotApplicableReason::TooManyParameters,
            format!(
                "clone requires {total_params} total params above cap {}",
                config.max_total_params
            ),
            total_params,
            divergence_params,
        )),
        (false, false, true) => Err(reject(
            NotApplicableReason::LowRoi,
            format!(
                "leaf ROI failed: {:.2} * {call_leaves} >= {body_leaves}",
                config.roi_multiplier
            ),
            total_params,
            divergence_params,
        )),
        (false, false, false) => Ok(()),
    }
}

pub(super) fn reject(
    reason: NotApplicableReason,
    message: String,
    total_params: usize,
    divergence_params: usize,
) -> Box<RefactorOutcome> {
    Box::new(RefactorOutcome {
        applicable: false,
        not_applicable_reason: Some(reason),
        message,
        target_module: None,
        total_params,
        divergence_params,
        exit_plan: None,
        edit_plan: None,
    })
}
