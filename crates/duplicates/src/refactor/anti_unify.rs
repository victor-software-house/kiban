//! Syntax-tree matcher, gain checks, placement, and [`EditPlan`] output.

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use kiban_core::error::KibanError;
use kiban_core::plan::{ByteEdit, EditPlan, FileEditPlan};
use kiban_syntax::lang::Language;
use kiban_syntax::{Node, Parser};
use serde::{Deserialize, Serialize};

use super::config::RefactorConfig;
use super::dataflow::{ExitPlan, OutputPresence, prune_overridden_outputs, synthesize_exits};
use super::render::{
    cross_file_import_line, import_insert_offset, render_call_site, render_shared_fn,
    supports_helper_synthesis, wrap_for_parse,
};
use super::scope::{collect_ast_declared_locals, resolve_free_input_annotations};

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
    if sites.len() < 2 {
        return Ok(reject(
            NotApplicableReason::TooFewSites,
            "need at least two clone sites to extract a shared function".to_owned(),
            0,
            0,
        ));
    }

    let Some(first) = sites.first() else {
        return Ok(reject(
            NotApplicableReason::TooFewSites,
            "missing clone sites".to_owned(),
            0,
            0,
        ));
    };
    let lang = first.lang;
    if !supports_helper_synthesis(lang) {
        return Ok(reject(
            NotApplicableReason::IncompatibleStructure,
            format!("helper synthesis is not implemented for {lang:?}"),
            0,
            0,
        ));
    }

    let ParsedSites {
        slices,
        leaf_streams,
        declared_per_site,
    } = match extract_and_parse_sites(lang, sites, config) {
        Ok(parsed) => parsed,
        Err(rejected) => return Ok(*rejected),
    };

    if let Some(rejected) = check_leaking_locals(sites, &declared_per_site, config) {
        return Ok(rejected);
    }

    let unified = match anti_unify_leaves(lang, &leaf_streams, &declared_per_site) {
        Ok(res) => res,
        Err(rejected) => return Ok(*rejected),
    };

    let divergence_params = unified.param_tuples.len();
    let free_inputs =
        collect_free_inputs(&leaf_streams, &declared_per_site, &unified.param_positions);
    let typed_free_inputs = match resolve_free_input_annotations(lang, sites, &free_inputs) {
        Ok(typed) => typed,
        Err(reason) => {
            return Ok(reject(
                NotApplicableReason::IncompatibleStructure,
                reason,
                divergence_params + free_inputs.len(),
                divergence_params,
            ));
        }
    };
    let total_params = divergence_params + free_inputs.len();
    let body_leaves = leaf_streams.first().map_or(0, Vec::len);

    if let Some(rejected) = check_caps_and_roi(total_params, divergence_params, body_leaves, config)
    {
        return Ok(rejected);
    }

    let exit_plan = synthesize_exits(
        lang,
        slices.first().copied().unwrap_or(""),
        OutputPresence::None,
    );
    let target_module = pick_placement(sites, placements);
    let patch_plan = match build_refactor_edit_plan(
        helper_name,
        lang,
        sites,
        &typed_free_inputs,
        &unified,
        &exit_plan,
        &target_module,
    )? {
        Ok(plan) => plan,
        Err(reason) => {
            return Ok(reject(
                NotApplicableReason::IncompatibleStructure,
                reason,
                total_params,
                divergence_params,
            ));
        }
    };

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

fn extract_and_parse_sites<'a>(
    lang: Language,
    sites: &'a [CloneSite],
    config: &RefactorConfig,
) -> Result<ParsedSites<'a>, Box<RefactorOutcome>> {
    let mut slices: Vec<&'a str> = Vec::with_capacity(sites.len());
    for site in sites {
        let Some(region) = site.source.get(site.byte_start..site.byte_end) else {
            return Err(Box::new(reject(
                NotApplicableReason::IncompatibleStructure,
                format!("invalid byte range in {}", site.path),
                0,
                0,
            )));
        };
        slices.push(region);
    }

    let mut parser = Parser::new();
    let Some(grammar) = lang.try_grammar() else {
        return Err(Box::new(reject(
            NotApplicableReason::SyntaxError,
            format!("grammar unavailable for {lang:?}"),
            0,
            0,
        )));
    };
    if parser.set_language(&grammar).is_err() {
        return Err(Box::new(reject(
            NotApplicableReason::SyntaxError,
            format!("grammar unavailable for {lang:?}"),
            0,
            0,
        )));
    }

    let mut leaf_streams: Vec<Vec<TokenLeaf>> = Vec::with_capacity(slices.len());
    let mut declared_per_site: Vec<BTreeSet<String>> = Vec::with_capacity(slices.len());
    for (idx, slice) in slices.iter().enumerate() {
        let wrapped = wrap_for_parse(lang, slice);
        let Some(tree) = parser.parse(&wrapped.code, None) else {
            return Err(Box::new(reject(
                NotApplicableReason::SyntaxError,
                format!("failed to parse site {idx}"),
                0,
                0,
            )));
        };
        if tree.root_node().has_error() && !config.best_effort {
            return Err(Box::new(reject(
                NotApplicableReason::SyntaxError,
                format!("syntax error in site {idx} under strict mode"),
                0,
                0,
            )));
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

    let Some(base_leaves) = leaf_streams.first() else {
        return Err(Box::new(reject(
            NotApplicableReason::TooFewSites,
            "missing leaves".to_owned(),
            0,
            0,
        )));
    };
    if base_leaves.len() < config.min_body_leaves {
        return Err(Box::new(reject(
            NotApplicableReason::LowRoi,
            format!(
                "body has {} leaves below min_body_leaves {}",
                base_leaves.len(),
                config.min_body_leaves
            ),
            0,
            0,
        )));
    }
    if leaf_streams
        .iter()
        .any(|stream| stream.len() != base_leaves.len())
    {
        return Err(Box::new(reject(
            NotApplicableReason::IncompatibleStructure,
            "clone sites differ in token structure and cannot anti-unify".to_owned(),
            0,
            0,
        )));
    }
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
) -> Option<RefactorOutcome> {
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
            return Some(reject(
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
    None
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
    let Some(base_leaves) = leaf_streams.first() else {
        return Err(Box::new(reject(
            NotApplicableReason::TooFewSites,
            "missing leaves".to_owned(),
            0,
            0,
        )));
    };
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
            return Err(Box::new(reject(
                NotApplicableReason::IncompatibleStructure,
                format!(
                    "incompatible syntax token {:?} at leaf position {pos}",
                    first_tok.text
                ),
                0,
                0,
            )));
        }
        let Some(inferred_ty) = infer_divergence_annotation(lang, leaf_streams, pos) else {
            return Err(Box::new(reject(
                NotApplicableReason::IncompatibleStructure,
                format!(
                    "cannot prove concrete parameter annotation for {:?} in {lang:?}",
                    first_tok.text
                ),
                0,
                0,
            )));
        };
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
) -> Option<RefactorOutcome> {
    if divergence_params > config.max_divergence_params {
        return Some(reject(
            NotApplicableReason::TooManyDivergences,
            format!(
                "clone requires {divergence_params} divergence params above cap {}",
                config.max_divergence_params
            ),
            total_params,
            divergence_params,
        ));
    }
    if total_params > config.max_total_params {
        return Some(reject(
            NotApplicableReason::TooManyParameters,
            format!(
                "clone requires {total_params} total params above cap {}",
                config.max_total_params
            ),
            total_params,
            divergence_params,
        ));
    }
    let call_leaves = 1 + total_params;
    let call_weighted = config.roi_multiplier * usize_to_f64(call_leaves);
    if call_weighted >= usize_to_f64(body_leaves) {
        return Some(reject(
            NotApplicableReason::LowRoi,
            format!(
                "leaf ROI failed: {:.2} * {call_leaves} >= {body_leaves}",
                config.roi_multiplier
            ),
            total_params,
            divergence_params,
        ));
    }
    None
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
            .get(site.byte_start..site.byte_end)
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
        entry.1.push(ByteEdit {
            start: site.byte_start,
            end: site.byte_end,
            replacement: format!("{call_expr}{suffix}"),
        });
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
    }))
}

fn reject(
    reason: NotApplicableReason,
    message: String,
    total_params: usize,
    divergence_params: usize,
) -> RefactorOutcome {
    RefactorOutcome {
        applicable: false,
        not_applicable_reason: Some(reason),
        message,
        target_module: None,
        total_params,
        divergence_params,
        exit_plan: None,
        edit_plan: None,
    }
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

struct TokenLeaf {
    node_name: String,
    text: String,
}

fn collect_range_leaves(
    root: Node<'_>,
    source: &[u8],
    range_start: usize,
    range_end: usize,
) -> Vec<TokenLeaf> {
    let mut leaves = Vec::new();
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        let atomic_literal = matches!(
            node.kind(),
            "string_literal" | "raw_string_literal" | "string" | "interpreted_string_literal"
        );
        if (node.child_count() == 0 || atomic_literal)
            && !node.is_extra()
            && node.start_byte() >= range_start
            && node.end_byte() <= range_end
            && let Some(text) = source
                .get(node.start_byte()..node.end_byte())
                .and_then(|b| str::from_utf8(b).ok())
        {
            leaves.push(TokenLeaf {
                node_name: node.kind().to_owned(),
                text: text.to_owned(),
            });
            if atomic_literal {
                while !cursor.goto_next_sibling() {
                    if !cursor.goto_parent() {
                        return leaves;
                    }
                }
                continue;
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return leaves;
            }
        }
    }
}

fn is_parameterizable_at(stream: &[TokenLeaf], pos: usize) -> bool {
    let Some(tok) = stream.get(pos) else {
        return false;
    };
    let is_literal = matches!(
        tok.node_name.as_str(),
        "string_content"
            | "string_literal"
            | "raw_string_literal"
            | "string"
            | "string_fragment"
            | "interpreted_string_literal"
            | "integer_literal"
            | "float_literal"
            | "number"
    );
    if is_literal {
        return true;
    }
    tok.node_name == "identifier" && is_value_ident_at(stream, pos)
}

fn is_value_ident_at(stream: &[TokenLeaf], pos: usize) -> bool {
    let prev = pos
        .checked_sub(1)
        .and_then(|i| stream.get(i))
        .map(|t| t.text.as_str());
    let next = stream.get(pos + 1).map(|t| t.text.as_str());
    if matches!(
        prev,
        Some("." | "::" | "let" | "mut" | "const" | "var" | "local" | "fn")
    ) {
        return false;
    }
    if matches!(next, Some("(" | "!" | "::" | ":")) {
        return false;
    }
    true
}

fn infer_divergence_annotation(
    lang: Language,
    leaf_streams: &[Vec<TokenLeaf>],
    pos: usize,
) -> Option<String> {
    let first_kind = leaf_streams.first()?.get(pos)?.node_name.as_str();
    let all_same_kind = leaf_streams
        .iter()
        .all(|s| s.get(pos).is_some_and(|t| t.node_name == first_kind));
    if !all_same_kind {
        return None;
    }
    match lang {
        Language::Rust => match first_kind {
            "string_literal" | "raw_string_literal" => Some("&str".to_owned()),
            _ => None,
        },
        Language::Go => match first_kind {
            "interpreted_string_literal" | "raw_string_literal" => Some("string".to_owned()),
            _ => None,
        },
        Language::TypeScript | Language::Tsx | Language::Luau => Some(String::new()),
        Language::Swift | Language::Nix | Language::Bash | Language::Toml | Language::Yaml => None,
    }
}

fn collect_free_inputs(
    leaf_streams: &[Vec<TokenLeaf>],
    declared_per_site: &[BTreeSet<String>],
    param_positions: &BTreeSet<usize>,
) -> Vec<String> {
    let Some(base) = leaf_streams.first() else {
        return Vec::new();
    };
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (pos, tok) in base.iter().enumerate() {
        if param_positions.contains(&pos)
            || tok.node_name != "identifier"
            || !is_value_ident_at(base, pos)
            || is_builtin_ident(&tok.text)
        {
            continue;
        }
        let shared_free = leaf_streams.iter().enumerate().all(|(idx, stream)| {
            let undeclared = declared_per_site
                .get(idx)
                .is_none_or(|set| !set.contains(&tok.text));
            undeclared && stream.get(pos).is_some_and(|other| other.text == tok.text)
        });
        if shared_free && seen.insert(tok.text.clone()) {
            out.push(tok.text.clone());
        }
    }
    out
}

fn is_builtin_ident(name: &str) -> bool {
    matches!(
        name,
        "true"
            | "false"
            | "self"
            | "Self"
            | "None"
            | "Some"
            | "Ok"
            | "Err"
            | "nil"
            | "null"
            | "undefined"
            | "this"
    )
}

fn mentions_ident(text: &str, ident: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|tok| tok == ident)
}

fn usize_to_f64(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}
