//! Read-only agent refactoring MCP tool handlers (`kiban_extract_file`,
//! `kiban_organize_imports`, `kiban_rename`).

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Result, anyhow};
use kiban_core::{
    plan::{BoundaryEnforcement, EditPlan, Plan, ReexportPolicy, VisibilityPromotion},
    trust::TrustLevel,
};
use kiban_duplicates::refactor::RefactorConfig;
use kiban_engine::imports::{organize_imports_edit_plan, organize_imports_for_buffer};
use kiban_index::{IndexConfig, WorkspaceIndex};
use kiban_lsp_client::{CliLspOverride, ExecutionSurface, LspBridge, LspBridgeConfig};
use kiban_stm::{
    RewriteRequest, StmConfig, build_edit_plan_for_file, compile_template, find_matches,
};
use kiban_syntax::{Parser, lang::Language};
use serde_json::{Value, json};

use super::tools::{mcp_workspace_trust, string_vec_arg, usize_arg};
use crate::commands::{
    lsp_bridge::{
        LspTypeOracle, enrich_refactor_outcome, rename_symbol_edit_plan, resolve_contained_file,
        validate_contained_target_path,
    },
    refactor::{
        extract_file::execute_extract_file_plan, resolve_refactor_config, run_clone_refactor,
    },
};

pub(super) fn run_tool_refactor(
    repo_root: &Path,
    plan: &Plan,
    index: &WorkspaceIndex,
    refreshed_files: usize,
    args: &Value,
) -> Result<(String, Value)> {
    if let (Some(pattern), Some(replace)) = (
        args.get("pattern").and_then(Value::as_str),
        args.get("replace").and_then(Value::as_str),
    ) {
        return run_tool_refactor_template(
            repo_root,
            plan,
            index,
            refreshed_files,
            args,
            pattern,
            replace,
        );
    }

    let mut rcfg: RefactorConfig = resolve_refactor_config(plan)?;
    if let Some(mult) = args.get("roi_multiplier").and_then(Value::as_f64) {
        rcfg.roi_multiplier = mult;
    }
    if let Some(cap) = usize_arg(args, "max_total_params") {
        rcfg.max_total_params = cap;
    }
    if let Some(cap) = usize_arg(args, "max_divergence_params") {
        rcfg.max_divergence_params = cap;
    }
    let helper_name = args
        .get("helper_name")
        .and_then(Value::as_str)
        .unwrap_or("extracted_shared_helper");
    let want_lsp = args.get("lsp").and_then(Value::as_bool).unwrap_or(false);
    let mut bridge = if want_lsp {
        open_mcp_lsp_bridge(repo_root, plan, ExecutionSurface::CliRefactor)?
    } else {
        None
    };
    let mut outcome = match bridge.as_mut() {
        Some(active) => {
            let mut oracle = LspTypeOracle::new(active);
            run_clone_refactor(
                repo_root,
                plan,
                Some(index),
                helper_name,
                &rcfg,
                Some(&mut oracle),
            )?
        }
        None => run_clone_refactor(repo_root, plan, Some(index), helper_name, &rcfg, None)?,
    };
    if let Some(active) = bridge.as_mut() {
        enrich_refactor_outcome(repo_root, active, &mut outcome);
    }
    let diff = outcome.edit_plan.as_ref().map_or_else(
        || "no extractable clones found\n".to_owned(),
        EditPlan::combined_diff,
    );
    let structured = json!({
        "refreshed_files": refreshed_files,
        "read_only": true,
        "outcomes": outcome.outcomes,
        "edit_plan": outcome.edit_plan
    });
    Ok((diff, structured))
}

fn run_tool_refactor_template(
    repo_root: &Path,
    plan: &Plan,
    index: &WorkspaceIndex,
    refreshed_files: usize,
    args: &Value,
    pattern: &str,
    replace: &str,
) -> Result<(String, Value)> {
    let lang_key = args
        .get("lang")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`kiban_refactor` with pattern/replace requires `lang`"))?;
    let lang =
        Language::parse_str(lang_key).ok_or_else(|| anyhow!("unknown language {lang_key:?}"))?;
    let stm_cfg = plan
        .overrides
        .get("stm")
        .map(StmConfig::from_json_override)
        .transpose()?
        .unwrap_or_default();
    let template = compile_template(lang, pattern, &stm_cfg, &[])?;
    let idx_cfg = IndexConfig::default();
    let mut parser = Parser::new();
    parser
        .set_language(&lang.grammar())
        .map_err(|err| anyhow!("grammar error: {err}"))?;

    let mut planned_files = Vec::new();
    for entry in index.entries() {
        if entry.lang != lang || !template.may_match_entry(entry, &idx_cfg) {
            continue;
        }
        let Ok(source) = fs::read_to_string(repo_root.join(&entry.path)) else {
            continue;
        };
        let Some(tree) = parser.parse(&source, None) else {
            continue;
        };
        let report = find_matches(&template, &tree, &source, &stm_cfg);
        if report.matches.is_empty() {
            continue;
        }
        let req = RewriteRequest {
            id: "kiban/mcp/refactor",
            summary: pattern,
            lang,
            file_path: PathBuf::from(&entry.path),
            replacement_template: replace,
            transform_luau: None,
        };
        let plan_for_file = build_edit_plan_for_file(&req, &source, &report.matches, &stm_cfg)?;
        planned_files.extend(plan_for_file.files);
    }
    let edit_plan = EditPlan {
        id: "kiban/mcp/refactor".to_owned(),
        summary: format!(
            "preview rewrite `{pattern}` across {} file(s)",
            planned_files.len()
        ),
        confidence: 0.95,
        files: planned_files,
        evidence: None,
    };
    let diff = edit_plan.combined_diff();
    Ok((
        diff,
        json!({
            "refreshed_files": refreshed_files,
            "read_only": true,
            "edit_plan": edit_plan
        }),
    ))
}

pub(super) fn run_tool_extract_file(
    repo_root: &Path,
    plan: &Plan,
    refreshed_files: usize,
    args: &Value,
) -> Result<(String, Value)> {
    let source = args
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`kiban_extract_file` requires `source`"))?;
    let target = args
        .get("target")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`kiban_extract_file` requires `target`"))?;
    let symbols = string_vec_arg(args, "symbols");
    if symbols.is_empty() {
        return Err(anyhow!(
            "`kiban_extract_file` requires at least one entry in `symbols`"
        ));
    }
    let _ = resolve_contained_file(repo_root, source)?;
    validate_contained_target_path(repo_root, target)?;

    let mut cfg = plan.resolve_extract_to_file_config()?;
    if let Some(raw) = args.get("reexport").and_then(Value::as_str) {
        cfg.reexport_at_origin = ReexportPolicy::parse(raw)?;
    }
    if let Some(raw) = args.get("visibility_promotion").and_then(Value::as_str) {
        cfg.visibility_promotion = VisibilityPromotion::parse(raw)?;
    }
    if let Some(val) = args.get("preserve_headers").and_then(Value::as_bool) {
        cfg.preserve_headers = val;
    }
    if let Some(val) = args.get("update_callers").and_then(Value::as_bool) {
        cfg.update_callers = val;
    }
    if let Some(raw) = args.get("enforce_boundaries").and_then(Value::as_str) {
        cfg.enforce_boundaries = BoundaryEnforcement::parse(raw)?;
    }
    if let Some(val) = args.get("allow_existing_target").and_then(Value::as_bool) {
        cfg.allow_existing_target = val;
    }

    let want_lsp = args.get("lsp").and_then(Value::as_bool).unwrap_or(false);
    let mut bridge = if want_lsp {
        open_mcp_lsp_bridge(repo_root, plan, ExecutionSurface::CliRefactor)?
    } else {
        None
    };
    let outcome = execute_extract_file_plan(
        repo_root,
        plan,
        source,
        target,
        &symbols,
        &cfg,
        bridge.as_mut(),
        &BTreeMap::new(),
    )?;
    let diff = outcome.plan_result.edit_plan.as_ref().map_or_else(
        || {
            outcome
                .plan_result
                .blocked_reason
                .clone()
                .unwrap_or_else(|| "extract-to-file not applicable\n".to_owned())
        },
        EditPlan::combined_diff,
    );
    let structured = json!({
        "refreshed_files": refreshed_files,
        "read_only": true,
        "outcome": outcome
    });
    Ok((diff, structured))
}

pub(super) fn run_tool_organize_imports(
    repo_root: &Path,
    plan: &Plan,
    index: &WorkspaceIndex,
    refreshed_files: usize,
    args: &Value,
) -> Result<(String, Value)> {
    let mut cfg = plan.resolve_imports_config()?.organize;
    cfg.enabled = true;
    if let Some(remove_unused) = args.get("remove_unused").and_then(Value::as_bool) {
        cfg.remove_unused = remove_unused;
    }

    let requested_paths = string_vec_arg(args, "paths");
    let explicit_paths = !requested_paths.is_empty();
    let target_paths: Vec<String> = if explicit_paths {
        requested_paths
    } else {
        index.entries().map(|entry| entry.path.clone()).collect()
    };

    let mut file_plans = Vec::new();
    for rel in target_paths {
        let resolved = match resolve_contained_file(repo_root, &rel) {
            Ok(path) => path,
            Err(err) if explicit_paths => return Err(err),
            Err(_) => continue,
        };
        let source = match fs::read_to_string(&resolved) {
            Ok(text) => text,
            Err(err) if explicit_paths => return Err(anyhow!("cannot read `{rel}`: {err}")),
            Err(_) => continue,
        };
        if let Some(outcome) = organize_imports_for_buffer(&rel, &source, &cfg)? {
            file_plans.push(outcome.file_plan);
        }
    }

    let edit_plan = (!file_plans.is_empty()).then(|| organize_imports_edit_plan(file_plans));
    let diff = edit_plan.as_ref().map_or_else(
        || "imports already organized\n".to_owned(),
        EditPlan::combined_diff,
    );
    let structured = json!({
        "refreshed_files": refreshed_files,
        "read_only": true,
        "edit_plan": edit_plan
    });
    Ok((diff, structured))
}

pub(super) fn run_tool_rename(
    repo_root: &Path,
    plan: &Plan,
    refreshed_files: usize,
    args: &Value,
) -> Result<(String, Value)> {
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`kiban_rename` requires `path`"))?;
    let new_name = args
        .get("new_name")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| anyhow!("`kiban_rename` requires a non-empty `new_name`"))?;
    let resolved = resolve_contained_file(repo_root, path)?;
    let source = fs::read_to_string(&resolved)?;
    let byte_offset = if let Some(offset) = usize_arg(args, "byte_offset") {
        offset.min(source.len())
    } else {
        let line = usize_arg(args, "line")
            .ok_or_else(|| anyhow!("`kiban_rename` requires `byte_offset` or `line`"))?;
        let col = usize_arg(args, "column").unwrap_or(1);
        line_col_to_byte_offset(&source, line, col)
    };

    let mut bridge = open_mcp_lsp_bridge(repo_root, plan, ExecutionSurface::CliRefactor)?
        .ok_or_else(|| {
            anyhow!("workspace is not trusted; run `kiban lsp trust` before `kiban_rename`")
        })?;
    let outcome = rename_symbol_edit_plan(repo_root, &mut bridge, path, byte_offset, new_name)?;
    let diff = outcome.edit_plan.as_ref().map_or_else(
        || "no rename edits returned by language server\n".to_owned(),
        EditPlan::combined_diff,
    );
    let structured = json!({
        "refreshed_files": refreshed_files,
        "read_only": true,
        "prepared": outcome.prepared,
        "evidence": outcome.evidence,
        "edit_plan": outcome.edit_plan
    });
    Ok((diff, structured))
}

pub(super) fn open_mcp_lsp_bridge(
    repo_root: &Path,
    plan: &Plan,
    surface: ExecutionSurface,
) -> Result<Option<LspBridge>> {
    let trust = mcp_workspace_trust(repo_root);
    if trust != TrustLevel::Trusted {
        return Ok(None);
    }
    let cfg = LspBridgeConfig::from_plan(plan)?;
    Ok(Some(LspBridge::new(
        repo_root.to_path_buf(),
        cfg,
        surface,
        CliLspOverride::ForceAuto,
        trust,
    )))
}

fn line_col_to_byte_offset(source: &str, line_one_based: usize, col_one_based: usize) -> usize {
    let target_line = line_one_based.saturating_sub(1);
    let target_col = col_one_based.saturating_sub(1);
    let mut cur_line = 0usize;
    let mut cur_col = 0usize;
    for (byte_idx, ch) in source.char_indices() {
        if cur_line == target_line && cur_col >= target_col {
            return byte_idx;
        }
        if ch == '\n' {
            if cur_line == target_line {
                return byte_idx;
            }
            cur_line += 1;
            cur_col = 0;
        } else {
            cur_col += ch.len_utf8();
        }
    }
    source.len()
}

#[cfg(test)]
mod tests {
    use indoc::indoc;

    use super::line_col_to_byte_offset;

    #[test]
    fn utf8_byte_columns_resolve_after_multibyte_prefix() {
        let src = indoc! {"
            // café
            const café = value;
        "};
        let line_start = src.find("const").expect("line 2 start");
        let val_pos = src.find("value").expect("value byte offset");
        let utf8_col = (val_pos - line_start) + 1;
        assert_eq!(line_col_to_byte_offset(src, 2, utf8_col), val_pos);
    }
}
