//! Syntax-tree matcher, gain checks, placement, and [`EditPlan`] output.

mod leaves;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::PathBuf,
};

use kiban_core::{
    error::KibanError,
    plan::{ByteEdit, EditPlan, FileEditPlan},
};
use kiban_syntax::{Parser, lang::Language};
use serde::{Deserialize, Serialize};

use self::leaves::{
    TokenLeaf, collect_free_inputs, collect_range_leaves, infer_divergence_annotation,
    is_parameterizable_at, mentions_ident, usize_to_f64,
};
use super::{
    config::RefactorConfig,
    dataflow::{ExitPlan, OutputPresence, prune_overridden_outputs, synthesize_exits},
    render::{
        cross_file_import_line, import_insert_offset, render_call_site, render_shared_fn,
        supports_helper_synthesis, wrap_for_parse,
    },
    scope::{collect_ast_declared_locals, resolve_free_input_annotations},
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
    match try_plan_extract_refactor(helper_name, sites, placements, config) {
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
) -> Result<RefactorOutcome, ExtractFailure> {
    let lang = validate_sites_lang(sites)?;
    let ParsedSites {
        slices,
        leaf_streams,
        declared_per_site,
    } = extract_and_parse_sites(lang, sites, config)?;
    check_leaking_locals(sites, &declared_per_site, config)?;
    let unified = anti_unify_leaves(lang, &leaf_streams, &declared_per_site)?;

    let divergence_params = unified.param_tuples.len();
    let free_inputs =
        collect_free_inputs(&leaf_streams, &declared_per_site, &unified.param_positions);
    let total_params = divergence_params + free_inputs.len();
    let typed_free_inputs =
        resolve_free_input_annotations(lang, sites, &free_inputs).map_err(|reason| {
            reject(
                NotApplicableReason::IncompatibleStructure,
                reason,
                total_params,
                divergence_params,
            )
        })?;
    let body_leaves = leaf_streams.first().map_or(0, Vec::len);
    check_caps_and_roi(total_params, divergence_params, body_leaves, config)?;

    let exit_plan = synthesize_exits(
        lang,
        slices.first().copied().unwrap_or(""),
        OutputPresence::None,
    );
    let target_module = pick_placement(sites, placements);
    let patch_plan = build_refactor_edit_plan(
        helper_name,
        lang,
        sites,
        &typed_free_inputs,
        &unified,
        &exit_plan,
        &target_module,
    )?
    .map_err(|reason| {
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

struct ParsedSites<'a> {
    slices: Vec<&'a str>,
    leaf_streams: Vec<Vec<TokenLeaf>>,
    declared_per_site: Vec<BTreeSet<String>>,
}

fn init_refactor_parser(lang: Language) -> Result<Parser, Box<RefactorOutcome>> {
    let mut parser = Parser::new();
    let grammar = lang.try_grammar().ok_or_else(|| {
        reject(
            NotApplicableReason::SyntaxError,
            format!("grammar unavailable for {lang:?}"),
            0,
            0,
        )
    })?;
    parser.set_language(&grammar).map_err(|err| {
        reject(
            NotApplicableReason::SyntaxError,
            format!("grammar unavailable for {lang:?}: {err}"),
            0,
            0,
        )
    })?;
    Ok(parser)
}

fn validate_leaf_streams(
    leaf_streams: &[Vec<TokenLeaf>],
    config: &RefactorConfig,
) -> Result<(), Box<RefactorOutcome>> {
    match leaf_streams.first() {
        None => Err(reject(
            NotApplicableReason::TooFewSites,
            "missing leaves".to_owned(),
            0,
            0,
        )),
        Some(base_leaves) if base_leaves.len() < config.min_body_leaves => Err(reject(
            NotApplicableReason::LowRoi,
            format!(
                "body has {} leaves below min_body_leaves {}",
                base_leaves.len(),
                config.min_body_leaves
            ),
            0,
            0,
        )),
        Some(base_leaves)
            if leaf_streams
                .iter()
                .any(|stream| stream.len() != base_leaves.len()) =>
        {
            Err(reject(
                NotApplicableReason::IncompatibleStructure,
                "clone sites differ in token structure and cannot anti-unify".to_owned(),
                0,
                0,
            ))
        }
        Some(_) => Ok(()),
    }
}

fn extract_and_parse_sites<'a>(
    lang: Language,
    sites: &'a [CloneSite],
    config: &RefactorConfig,
) -> Result<ParsedSites<'a>, Box<RefactorOutcome>> {
    let slices: Vec<&'a str> = sites
        .iter()
        .map(|site| {
            site.source
                .get(site.byte_start..site.byte_end)
                .ok_or_else(|| {
                    reject(
                        NotApplicableReason::IncompatibleStructure,
                        format!("invalid byte range in {}", site.path),
                        0,
                        0,
                    )
                })
        })
        .collect::<Result<_, _>>()?;

    let mut parser = init_refactor_parser(lang)?;
    let mut leaf_streams: Vec<Vec<TokenLeaf>> = Vec::with_capacity(slices.len());
    let mut declared_per_site: Vec<BTreeSet<String>> = Vec::with_capacity(slices.len());
    for (idx, slice) in slices.iter().enumerate() {
        let wrapped = wrap_for_parse(lang, slice);
        let tree = parser.parse(&wrapped.code, None).ok_or_else(|| {
            reject(
                NotApplicableReason::SyntaxError,
                format!("failed to parse site {idx}"),
                0,
                0,
            )
        })?;
        if tree.root_node().has_error() && !config.best_effort {
            return Err(reject(
                NotApplicableReason::SyntaxError,
                format!("syntax error in site {idx} under strict mode"),
                0,
                0,
            ));
        }
        leaf_streams.push(collect_range_leaves(
            tree.root_node(),
            wrapped.code.as_bytes(),
            wrapped.start,
            wrapped.end,
        ));
        declared_per_site.push(collect_ast_declared_locals(
            tree.root_node(),
            wrapped.code.as_bytes(),
            wrapped.start,
            wrapped.end,
        ));
    }

    validate_leaf_streams(&leaf_streams, config)?;
    Ok(ParsedSites {
        slices,
        leaf_streams,
        declared_per_site,
    })
}

fn check_leaking_locals(
    sites: &[CloneSite],
    declared_per_site: &[BTreeSet<String>],
    config: &RefactorConfig,
) -> Result<(), Box<RefactorOutcome>> {
    for (idx, site) in sites.iter().enumerate() {
        let Some(declared) = declared_per_site.get(idx) else {
            continue;
        };
        let leaked: Vec<String> = declared
            .iter()
            .filter(|name| mentions_ident(&site.post_region_source, name))
            .cloned()
            .collect();
        let surviving = if config.prune_dead_writes {
            prune_overridden_outputs(&leaked, &site.post_region_source)
        } else {
            leaked
        };
        if !surviving.is_empty() {
            return Err(reject(
                NotApplicableReason::LeakingInnerLocal,
                format!(
                    "inner local(s) ({}) leak after region in {}",
                    surviving.join(", "),
                    site.path
                ),
                0,
                0,
            ));
        }
    }
    Ok(())
}

struct AntiUnifyResult {
    param_tuples: Vec<Vec<String>>,
    param_annotations: Vec<String>,
    param_positions: BTreeSet<usize>,
    body_tokens: Vec<String>,
}

fn anti_unify_leaves(
    lang: Language,
    leaf_streams: &[Vec<TokenLeaf>],
    declared_per_site: &[BTreeSet<String>],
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
    let mut param_positions: BTreeSet<usize> = BTreeSet::new();
    let mut tuple_to_param: BTreeMap<Vec<String>, String> = BTreeMap::new();
    let mut body_tokens: Vec<String> = Vec::with_capacity(base_leaves.len());

    for pos in 0..base_leaves.len() {
        let Some(first_tok) = base_leaves.get(pos) else {
            continue;
        };
        let texts: Vec<String> = leaf_streams
            .iter()
            .filter_map(|stream| stream.get(pos).map(|tok| tok.text.clone()))
            .collect();
        if texts.iter().all(|t| t == &first_tok.text) {
            body_tokens.push(first_tok.text.clone());
            continue;
        }
        let is_internal_local = texts.iter().enumerate().all(|(site_idx, name)| {
            declared_per_site
                .get(site_idx)
                .is_some_and(|set| set.contains(name))
        });
        if is_internal_local {
            body_tokens.push(first_tok.text.clone());
            continue;
        }
        let kinds_compatible = leaf_streams
            .iter()
            .all(|stream| is_parameterizable_at(stream, pos));
        if !kinds_compatible {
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
        let inferred_ty =
            infer_divergence_annotation(lang, leaf_streams, pos).ok_or_else(|| {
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
        param_positions.insert(pos);
        let param_name = tuple_to_param
            .entry(texts.clone())
            .or_insert_with(|| {
                let name = format!("p{}", param_tuples.len());
                param_tuples.push(texts);
                param_annotations.push(inferred_ty);
                name
            })
            .clone();
        body_tokens.push(param_name);
    }

    Ok(AntiUnifyResult {
        param_tuples,
        param_annotations,
        param_positions,
        body_tokens,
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

fn build_refactor_edit_plan(
    helper_name: &str,
    lang: Language,
    sites: &[CloneSite],
    typed_free_inputs: &[(String, String)],
    unified: &AntiUnifyResult,
    exit_plan: &ExitPlan,
    target_module: &str,
) -> Result<Result<EditPlan, String>, KibanError> {
    let mut all_params: Vec<(String, String)> = typed_free_inputs.to_vec();
    for (idx, ann) in unified.param_annotations.iter().enumerate() {
        all_params.push((format!("p{idx}"), ann.clone()));
    }
    let fn_def = render_shared_fn(
        lang,
        helper_name,
        &all_params,
        &unified.body_tokens,
        exit_plan,
    );

    let mut edits_by_file: BTreeMap<String, (String, Vec<ByteEdit>)> = BTreeMap::new();
    let mut imported_files: BTreeSet<String> = BTreeSet::new();
    for (site_idx, site) in sites.iter().enumerate() {
        let mut call_args: Vec<String> = typed_free_inputs
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        for tuple in &unified.param_tuples {
            if let Some(arg) = tuple.get(site_idx) {
                call_args.push(arg.clone());
            }
        }
        let call_expr = render_call_site(lang, helper_name, &call_args, exit_plan);
        let suffix = if site
            .source
            .get(site.byte_range())
            .is_some_and(|s| s.ends_with('\n'))
        {
            "\n"
        } else {
            ""
        };
        let entry = edits_by_file
            .entry(site.path.clone())
            .or_insert_with(|| (site.source.clone(), Vec::new()));
        if imported_files.insert(site.path.clone()) {
            match cross_file_import_line(lang, &site.path, target_module, helper_name) {
                Ok(Some(import_stmt)) => {
                    let insert_at = import_insert_offset(lang, &site.source).min(site.byte_start);
                    entry.1.push(ByteEdit {
                        start: insert_at,
                        end: insert_at,
                        replacement: import_stmt,
                    });
                }
                Ok(None) => {}
                Err(reason) => return Ok(Err(reason)),
            }
        }
        entry.1.push(ByteEdit::replace(
            site.byte_start,
            site.byte_end,
            format!("{call_expr}{suffix}"),
        ));
    }

    if let Some((target_src, target_edits)) = edits_by_file.get_mut(target_module) {
        let end = target_src.len();
        target_edits.push(ByteEdit {
            start: end,
            end,
            replacement: ["", &fn_def, ""].join("\n"),
        });
    }

    let mut file_plans = Vec::with_capacity(edits_by_file.len());
    for (path, (original, edits)) in edits_by_file {
        file_plans.push(FileEditPlan::new(PathBuf::from(path), &original, edits)?);
    }

    Ok(Ok(EditPlan {
        id: format!("refactor/extract/{helper_name}"),
        summary: format!(
            "extract shared function `{helper_name}` across {} sites into {target_module}",
            sites.len()
        ),
        confidence: 0.92,
        files: file_plans,
        evidence: None,
    }))
}

fn reject(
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

fn pick_placement(sites: &[CloneSite], placements: &[PlacementCandidate]) -> String {
    let mut safe: Vec<&PlacementCandidate> = placements
        .iter()
        .filter(|cand| !cand.introduces_cycle)
        .collect();
    safe.sort_by(|a, b| b.fan_in.cmp(&a.fan_in).then_with(|| a.path.cmp(&b.path)));
    if let Some(best) = safe.first() {
        return best.path.clone();
    }
    sites
        .first()
        .map_or_else(|| "shared.rs".to_owned(), |s| s.path.clone())
}
