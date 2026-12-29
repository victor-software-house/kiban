//! Builds pure [`EditPlan`] patches and picks target files.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use kiban_core::{
    error::KibanError,
    plan::{ByteEdit, EditPlan, FileEditPlan},
};
use kiban_syntax::lang::Language;

use super::{
    AntiUnifyResult, CloneSite, PlacementCandidate,
    output::{BindingMutability, OutputBinding},
    whole_fn::WholeFnMatch,
};
use crate::refactor::{
    dataflow::ExitPlan,
    render::{
        CallSiteBinding, ExtractedReturn, cross_file_import_line, import_insert_offset,
        import_trailing_separator, render_call_site, render_shared_fn,
    },
    scope::ResolvedFreeInput,
};

pub(super) struct RefactorPlanInputs<'a> {
    pub(super) helper_name: &'a str,
    pub(super) lang: Language,
    pub(super) sites: &'a [CloneSite],
    pub(super) typed_free_inputs: &'a [ResolvedFreeInput],
    pub(super) unified: &'a AntiUnifyResult,
    pub(super) whole_fn: Option<&'a WholeFnMatch>,
    pub(super) output_binding: &'a OutputBinding,
    pub(super) exit_plan: &'a ExitPlan,
    pub(super) target_module: &'a str,
}

pub(super) fn build_refactor_edit_plan(
    inputs: &RefactorPlanInputs<'_>,
) -> Result<Result<EditPlan, String>, KibanError> {
    let all_params = collect_helper_params(inputs);
    let return_spec = select_extracted_return(inputs.output_binding);
    let fn_def = render_shared_fn(
        inputs.lang,
        inputs.helper_name,
        &all_params,
        &inputs.unified.body,
        inputs.exit_plan,
        &return_spec,
    );

    let mut edits_by_file: BTreeMap<String, (String, Vec<ByteEdit>)> = BTreeMap::new();
    let mut imported_files: BTreeSet<String> = BTreeSet::new();
    for (site_idx, site) in inputs.sites.iter().enumerate() {
        if let Err(reason) = append_site_edits(
            inputs,
            site_idx,
            site,
            &mut edits_by_file,
            &mut imported_files,
        ) {
            return Ok(Err(reason));
        }
    }

    if let Some((target_src, target_edits)) = edits_by_file.get_mut(inputs.target_module) {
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
        id: format!("refactor/extract/{}", inputs.helper_name),
        summary: format!(
            "extract shared function `{}` across {} sites into {}",
            inputs.helper_name,
            inputs.sites.len(),
            inputs.target_module
        ),
        confidence: 0.92,
        files: file_plans,
        evidence: None,
    }))
}

fn append_site_edits(
    inputs: &RefactorPlanInputs<'_>,
    site_idx: usize,
    site: &CloneSite,
    edits_by_file: &mut BTreeMap<String, (String, Vec<ByteEdit>)>,
    imported_files: &mut BTreeSet<String>,
) -> Result<(), String> {
    let call_args = collect_call_args(inputs, site_idx);
    let call_binding = select_call_binding(
        inputs.lang,
        inputs.output_binding,
        inputs.exit_plan,
        site_idx,
    );
    let call_expr = render_call_site(
        inputs.lang,
        inputs.helper_name,
        &call_args,
        inputs.exit_plan,
        &call_binding,
    );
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
    if imported_files.insert(site.path.clone())
        && let Some(import_stmt) = cross_file_import_line(
            inputs.lang,
            &site.path,
            inputs.target_module,
            inputs.helper_name,
        )?
    {
        let insert_at = import_insert_offset(inputs.lang, &site.source).min(site.byte_start);
        let sep = import_trailing_separator(inputs.lang, &site.source, insert_at);
        entry.1.push(ByteEdit {
            start: insert_at,
            end: insert_at,
            replacement: format!("{import_stmt}{sep}"),
        });
    }
    entry.1.push(ByteEdit::replace(
        site.byte_start,
        site.byte_end,
        format!("{call_expr}{suffix}"),
    ));
    Ok(())
}

fn collect_helper_params(inputs: &RefactorPlanInputs<'_>) -> Vec<(String, String)> {
    let mut all_params: Vec<(String, String)> = Vec::new();
    if let Some(wf) = inputs.whole_fn {
        for param in &wf.canonical_params {
            all_params.push((param.binding.clone(), param.annotation.clone()));
        }
    }
    all_params.extend(
        inputs
            .typed_free_inputs
            .iter()
            .map(|input| (input.name.clone(), input.annotation.clone())),
    );
    for (idx, ann) in inputs.unified.param_annotations.iter().enumerate() {
        all_params.push((format!("p{idx}"), ann.clone()));
    }
    all_params
}

fn collect_call_args(inputs: &RefactorPlanInputs<'_>, site_idx: usize) -> Vec<String> {
    let mut call_args: Vec<String> = Vec::new();
    if let Some(site_params) = inputs
        .whole_fn
        .and_then(|wf| wf.site_param_names.get(site_idx))
    {
        call_args.extend(site_params.iter().cloned());
    }
    call_args.extend(
        inputs
            .typed_free_inputs
            .iter()
            .map(|input| input.call_arg.clone()),
    );
    for tuple in &inputs.unified.param_tuples {
        if let Some(arg) = tuple.get(site_idx) {
            call_args.push(arg.clone());
        }
    }
    call_args
}

fn select_extracted_return(output_binding: &OutputBinding) -> ExtractedReturn<'_> {
    match output_binding {
        OutputBinding::None => ExtractedReturn::None,
        OutputBinding::WholeFn { return_annotation } => ExtractedReturn::WholeFn {
            return_annotation: return_annotation.as_deref(),
        },
        OutputBinding::SingleLocal {
            canonical_name,
            site_names: _,
            annotation,
            mutated_after: _,
            exit_wrap,
        } => ExtractedReturn::SingleLocal {
            canonical_local: canonical_name.as_str(),
            annotation: annotation.as_str(),
            exit_wrap,
        },
        OutputBinding::MultipleLocals {
            canonical_names,
            site_names: _,
            annotations,
            mutated_after: _,
            exit_wrap,
        } => ExtractedReturn::MultipleLocals {
            canonical_locals: canonical_names.as_slice(),
            annotations: annotations.as_slice(),
            exit_wrap,
        },
    }
}

fn select_call_binding<'a>(
    lang: Language,
    output_binding: &'a OutputBinding,
    exit_plan: &ExitPlan,
    site_idx: usize,
) -> CallSiteBinding<'a> {
    match output_binding {
        OutputBinding::None => CallSiteBinding::Statement,
        OutputBinding::WholeFn { return_annotation } => {
            let has_ts_return_val = matches!(lang, Language::TypeScript | Language::Tsx)
                && exit_plan
                    .jump_targets
                    .iter()
                    .any(|target| target == "return_value");
            if return_annotation.is_some() || has_ts_return_val {
                CallSiteBinding::ForwardReturn
            } else {
                CallSiteBinding::ForwardVoid
            }
        }
        OutputBinding::SingleLocal {
            canonical_name: _,
            site_names,
            annotation: _,
            mutated_after,
            exit_wrap,
        } => CallSiteBinding::BindSingle {
            var: site_names.get(site_idx).map_or("", String::as_str),
            mutability: mutated_after
                .get(site_idx)
                .copied()
                .unwrap_or(BindingMutability::Immutable),
            try_op: exit_wrap.needs_try_op(),
        },
        OutputBinding::MultipleLocals {
            canonical_names: _,
            site_names,
            annotations: _,
            mutated_after,
            exit_wrap,
        } => CallSiteBinding::BindTuple {
            vars: site_names.get(site_idx).map_or(&[], Vec::as_slice),
            mutabilities: mutated_after.get(site_idx).map_or(&[], Vec::as_slice),
            try_op: exit_wrap.needs_try_op(),
        },
    }
}

pub(super) fn pick_placement(sites: &[CloneSite], placements: &[PlacementCandidate]) -> String {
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
