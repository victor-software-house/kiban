//! Lazy `extract-to-file` code actions for `kiban lsp`.

use std::{collections::BTreeMap, fs, path::Path};

use kiban_core::plan::Plan;
use kiban_engine::extract_file::decls_in_byte_range;
use kiban_syntax::lang::Language;
use lsp_server::{Request, Response};

use super::{
    convert::{
        CodeActionDoc, build_code_actions, edit_plan_to_workspace_edit, position_to_byte_offset,
        resolve_code_action,
    },
    proto::{
        CODE_ACTION_KIND_ORGANIZE_IMPORTS, CODE_ACTION_KIND_REFACTOR_EXTRACT, CodeAction,
        CodeActionParams, CodeActionResolveToken, Range, Uri,
    },
    session::OpenDocument,
};
use crate::commands::refactor::execute_extract_file_plan;

const INVALID_PARAMS: i32 = -32602;
const INTERNAL_ERROR: i32 = -32603;

/// Handles `textDocument/codeAction` requests using open session documents.
pub(super) fn handle_code_action_request(
    repo_root: &Path,
    plan: &Plan,
    documents: &BTreeMap<String, OpenDocument>,
    req: Request,
) -> Response {
    let params: CodeActionParams = match serde_json::from_value(req.params) {
        Ok(parsed) => parsed,
        Err(err) => {
            return Response::new_err(req.id, INVALID_PARAMS, format!("invalid params: {err}"));
        }
    };
    let organize_cfg = plan.resolve_imports_config().map_or_default(|c| c.organize);
    let only = params.context.only.as_deref();
    let wants_extract = only.is_none_or(|kinds| {
        kinds.is_empty()
            || kinds.iter().any(|kind| {
                kind == CODE_ACTION_KIND_REFACTOR_EXTRACT
                    || kind == "refactor"
                    || kind.starts_with("refactor.extract.")
                    || kind.is_empty()
            })
    });
    let key = params.text_document.uri.as_str();
    let actions = documents.get(key).map_or_else(Vec::new, |doc| {
        let view = CodeActionDoc {
            uri: &doc.uri,
            rel_path: &doc.rel_path,
            source: &doc.text,
            diagnostics: &doc.diagnostics,
        };
        let mut list = build_code_actions(repo_root, &view, params.range, only, &organize_cfg);
        if wants_extract {
            list.extend(extract_to_file_actions(
                &doc.uri,
                &doc.rel_path,
                &doc.text,
                params.range,
            ));
        }
        list
    });
    match serde_json::to_value(actions) {
        Ok(val) => Response::new_ok(req.id, val),
        Err(err) => Response::new_err(req.id, INTERNAL_ERROR, err.to_string()),
    }
}

/// Handles `codeAction/resolve` requests for quick fixes, import sorting, and
/// file moves.
pub(super) fn handle_code_action_resolve_request(
    repo_root: &Path,
    plan: &Plan,
    documents: &BTreeMap<String, OpenDocument>,
    req: Request,
) -> Response {
    let action: CodeAction = match serde_json::from_value(req.params) {
        Ok(parsed) => parsed,
        Err(err) => {
            return Response::new_err(req.id, INVALID_PARAMS, format!("invalid params: {err}"));
        }
    };
    let organize_cfg = plan.resolve_imports_config().map_or_default(|c| c.organize);
    let resolved = match action.resolve_token.clone() {
        Some(CodeActionResolveToken {
            ref uri,
            expected_content_hash: _,
            diagnostic_index: Some(_),
            action_category: _,
            extract_rel_path: _,
            extract_symbols: _,
            extract_target_path: _,
        }) => documents.get(uri.as_str()).map_or_else(
            || action.clone(),
            |doc| {
                resolve_code_action(
                    &doc.uri,
                    &doc.rel_path,
                    &doc.text,
                    &doc.diagnostics,
                    &organize_cfg,
                    action.clone(),
                )
            },
        ),
        Some(CodeActionResolveToken {
            ref uri,
            expected_content_hash: _,
            diagnostic_index: None,
            action_category: Some(ref cat),
            extract_rel_path: _,
            extract_symbols: _,
            extract_target_path: _,
        }) if cat == CODE_ACTION_KIND_ORGANIZE_IMPORTS => documents.get(uri.as_str()).map_or_else(
            || action.clone(),
            |doc| {
                resolve_code_action(
                    &doc.uri,
                    &doc.rel_path,
                    &doc.text,
                    &doc.diagnostics,
                    &organize_cfg,
                    action.clone(),
                )
            },
        ),
        Some(CodeActionResolveToken {
            uri,
            expected_content_hash,
            diagnostic_index: _,
            action_category: _,
            extract_rel_path: Some(rel_path),
            extract_symbols: Some(symbols),
            extract_target_path: Some(target_path),
        }) => documents.get(uri.as_str()).map_or_else(
            || action.clone(),
            |doc| {
                let open_buffers: BTreeMap<String, String> = documents
                    .values()
                    .map(|d| (d.rel_path.clone(), d.text.clone()))
                    .collect();
                resolve_extract_action(
                    repo_root,
                    plan,
                    &open_buffers,
                    &doc.text,
                    &rel_path,
                    &symbols,
                    &target_path,
                    &expected_content_hash,
                    action.clone(),
                )
            },
        ),
        Some(_) | None => action,
    };
    match serde_json::to_value(resolved) {
        Ok(val) => Response::new_ok(req.id, val),
        Err(err) => Response::new_err(req.id, INTERNAL_ERROR, err.to_string()),
    }
}

/// Emits lazy `refactor.extract` actions for items in `requested_range`.
pub(super) fn extract_to_file_actions(
    uri: &Uri,
    rel_path: &str,
    source: &str,
    requested_range: Range,
) -> Vec<CodeAction> {
    let start_byte = position_to_byte_offset(source, requested_range.start);
    let end_byte = position_to_byte_offset(source, requested_range.end).max(start_byte);
    let items = Language::detect(Path::new(rel_path), source.as_bytes())
        .filter(|lang| {
            matches!(
                lang,
                Language::Rust | Language::TypeScript | Language::Tsx | Language::Go
            )
        })
        .and_then(|lang| decls_in_byte_range(lang, source, start_byte, end_byte).ok())
        .unwrap_or_default();
    if items.is_empty() {
        return Vec::new();
    }

    let content_hash = blake3::hash(source.as_bytes()).to_hex().to_string();
    items
        .into_iter()
        .map(|decl| {
            let target_path = suggest_sibling_target(rel_path, &decl.name);
            CodeAction {
                title: format!("Extract `{}` to `{target_path}`", decl.name),
                action_category: Some(CODE_ACTION_KIND_REFACTOR_EXTRACT.to_owned()),
                diagnostics: None,
                is_preferred: Some(false),
                edit: None,
                resolve_token: Some(CodeActionResolveToken {
                    uri: uri.clone(),
                    expected_content_hash: content_hash.clone(),
                    diagnostic_index: None,
                    action_category: None,
                    extract_rel_path: Some(rel_path.to_owned()),
                    extract_symbols: Some(vec![decl.name]),
                    extract_target_path: Some(target_path),
                }),
            }
        })
        .collect()
}

/// Resolves one lazy `extract-to-file` action into a multi-file
/// `WorkspaceEdit`.
#[expect(
    clippy::too_many_arguments,
    reason = "internal LSP codeAction/resolve handler forwarding resolved token fields"
)]
pub(super) fn resolve_extract_action(
    repo_root: &Path,
    plan: &Plan,
    open_buffers: &BTreeMap<String, String>,
    source: &str,
    rel_path: &str,
    symbols: &[String],
    target_path: &str,
    expected_content_hash: &str,
    mut action: CodeAction,
) -> CodeAction {
    let current_hash = blake3::hash(source.as_bytes()).to_hex();
    let edit_plan = (current_hash.as_str() == expected_content_hash)
        .then(|| plan.resolve_extract_to_file_config().ok())
        .flatten()
        .and_then(|cfg| {
            execute_extract_file_plan(
                repo_root,
                plan,
                rel_path,
                target_path,
                symbols,
                &cfg,
                None,
                open_buffers,
            )
            .ok()
        })
        .and_then(|outcome| outcome.plan_result.edit_plan);

    if let Some(ep) = edit_plan {
        let mut sources = open_buffers.clone();
        for fp in &ep.files {
            let key = fp.file_path.to_string_lossy().replace('\\', "/");
            if !fp.is_new_file
                && !sources.contains_key(&key)
                && let Ok(disk_src) = fs::read_to_string(repo_root.join(&key))
            {
                sources.insert(key, disk_src);
            }
        }
        action.edit = Some(edit_plan_to_workspace_edit(repo_root, &sources, &ep));
    }
    action
}

fn suggest_sibling_target(source_rel: &str, symbol_name: &str) -> String {
    let src_path = Path::new(source_rel);
    let ext = src_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("txt");
    let dir = src_path
        .parent()
        .map_or_default(|p| p.to_string_lossy().replace('\\', "/"));
    let stem = to_snake_stem(symbol_name);
    let candidate = if dir.is_empty() {
        format!("{stem}.{ext}")
    } else {
        format!("{dir}/{stem}.{ext}")
    };
    if candidate == source_rel {
        if dir.is_empty() {
            format!("{stem}_extracted.{ext}")
        } else {
            format!("{dir}/{stem}_extracted.{ext}")
        }
    } else {
        candidate
    }
}

fn to_snake_stem(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (idx, ch) in name.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if idx > 0 && !out.ends_with('_') {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        }
    }
    if out.is_empty() { "extracted".to_owned() } else { out }
}
