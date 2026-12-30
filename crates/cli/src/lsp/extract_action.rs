//! Lazy `extract-to-file` and duplicate-extract code actions for `kiban lsp`.

mod duplicates;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use kiban_arch::{ArchConfig, simulate_extract_boundaries};
use kiban_core::plan::{
    BoundaryEnforcement, EditPlan, ExtractToFileConfig, OrganizeImportsConfig, Plan,
};
use kiban_engine::extract_file::{ExtractFileRequest, decls_in_byte_range, plan_extract_to_file};
use kiban_index::WorkspaceIndex;
use kiban_syntax::lang::{Language, LanguageId};
use lsp_server::{Request, Response};

use self::duplicates::{duplicate_extract_actions, resolve_duplicate_extract_action};
use super::{
    convert::{
        CodeActionDoc, build_code_actions, edit_plan_to_workspace_edit, position_to_byte_offset,
        resolve_code_action,
    },
    proto::{
        CODE_ACTION_KIND_ORGANIZE_IMPORTS, CODE_ACTION_KIND_REFACTOR_EXTRACT,
        ClientFileCreateSupport, CodeAction, CodeActionParams, CodeActionResolveToken, Range, Uri,
        WorkspaceEdit,
    },
    session::OpenDocument,
};

const INVALID_PARAMS: i32 = -32602;
const INTERNAL_ERROR: i32 = -32603;

/// Handles `textDocument/codeAction` requests using open session documents.
pub(super) fn handle_code_action_request(
    repo_root: &Path,
    plan: &Plan,
    documents: &BTreeMap<String, OpenDocument>,
    file_create_support: ClientFileCreateSupport,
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
    let wants_extract_kind = only.is_none_or(|kinds| {
        kinds.is_empty()
            || kinds.iter().any(|kind| {
                kind == CODE_ACTION_KIND_REFACTOR_EXTRACT
                    || kind == "refactor"
                    || kind.starts_with("refactor.extract.")
                    || kind.is_empty()
            })
    });
    let wants_extract_file =
        file_create_support == ClientFileCreateSupport::Supported && wants_extract_kind;
    let key = params.text_document.uri.as_str();
    let actions = documents.get(key).map_or_else(Vec::new, |doc| {
        let view = CodeActionDoc {
            uri: &doc.uri,
            rel_path: &doc.rel_path,
            source: &doc.text,
            diagnostics: &doc.diagnostics,
        };
        let mut list = build_code_actions(repo_root, &view, params.range, only, &organize_cfg);
        if wants_extract_kind {
            list.extend(duplicate_extract_actions(
                repo_root,
                &doc.uri,
                &doc.text,
                &doc.diagnostics,
                params.range,
            ));
        }
        if wants_extract_file {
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
    workspace_index: &WorkspaceIndex,
    file_create_support: ClientFileCreateSupport,
    req: Request,
) -> Response {
    let action: CodeAction = match serde_json::from_value(req.params) {
        Ok(parsed) => parsed,
        Err(err) => {
            return Response::new_err(req.id, INVALID_PARAMS, format!("invalid params: {err}"));
        }
    };
    let organize_cfg = plan.resolve_imports_config().map_or_default(|c| c.organize);
    let resolved = resolve_code_action_dispatch(
        repo_root,
        plan,
        documents,
        workspace_index,
        file_create_support,
        &organize_cfg,
        action,
    );
    match serde_json::to_value(resolved) {
        Ok(val) => Response::new_ok(req.id, val),
        Err(err) => Response::new_err(req.id, INTERNAL_ERROR, err.to_string()),
    }
}

fn collect_open_buffers(documents: &BTreeMap<String, OpenDocument>) -> BTreeMap<String, String> {
    documents
        .values()
        .map(|d| (d.rel_path.clone(), d.text.clone()))
        .collect()
}

fn resolve_code_action_dispatch(
    repo_root: &Path,
    plan: &Plan,
    documents: &BTreeMap<String, OpenDocument>,
    workspace_index: &WorkspaceIndex,
    file_create_support: ClientFileCreateSupport,
    organize_cfg: &OrganizeImportsConfig,
    action: CodeAction,
) -> CodeAction {
    let Some((token, doc)) = action
        .resolve_token
        .clone()
        .and_then(|token| documents.get(token.uri.as_str()).map(|doc| (token, doc)))
    else {
        return action;
    };
    match token {
        CodeActionResolveToken {
            uri: _,
            expected_content_hash: _,
            diagnostic_index: Some(_),
            action_category: Some(ref cat),
            extract_rel_path: _,
            extract_symbols: _,
            extract_target_path: _,
        } if cat == CODE_ACTION_KIND_REFACTOR_EXTRACT => {
            let open_buffers = collect_open_buffers(documents);
            resolve_duplicate_extract_action(
                repo_root,
                plan,
                &open_buffers,
                &doc.rel_path,
                &doc.text,
                &doc.diagnostics,
                action,
            )
        }
        CodeActionResolveToken {
            uri: _,
            expected_content_hash: _,
            diagnostic_index: Some(_),
            action_category: _,
            extract_rel_path: _,
            extract_symbols: _,
            extract_target_path: _,
        } => resolve_code_action(
            &doc.uri,
            &doc.rel_path,
            &doc.text,
            &doc.diagnostics,
            organize_cfg,
            action,
        ),
        CodeActionResolveToken {
            uri: _,
            expected_content_hash: _,
            diagnostic_index: None,
            action_category: Some(ref cat),
            extract_rel_path: _,
            extract_symbols: _,
            extract_target_path: _,
        } if cat == CODE_ACTION_KIND_ORGANIZE_IMPORTS => resolve_code_action(
            &doc.uri,
            &doc.rel_path,
            &doc.text,
            &doc.diagnostics,
            organize_cfg,
            action,
        ),
        CodeActionResolveToken {
            uri: _,
            expected_content_hash,
            diagnostic_index: _,
            action_category: _,
            extract_rel_path: Some(rel_path),
            extract_symbols: Some(symbols),
            extract_target_path: Some(target_path),
        } => {
            let open_buffers = collect_open_buffers(documents);
            resolve_extract_action(
                &ExtractResolveInput {
                    repo_root,
                    plan,
                    workspace_index,
                    open_buffers: &open_buffers,
                    source: &doc.text,
                    rel_path: &rel_path,
                    target_path: &target_path,
                    expected_content_hash: &expected_content_hash,
                    file_create_support,
                },
                &symbols,
                action,
            )
        }
        _ => action,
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

struct ExtractResolveInput<'a> {
    repo_root: &'a Path,
    plan: &'a Plan,
    workspace_index: &'a WorkspaceIndex,
    open_buffers: &'a BTreeMap<String, String>,
    source: &'a str,
    rel_path: &'a str,
    target_path: &'a str,
    expected_content_hash: &'a str,
    file_create_support: ClientFileCreateSupport,
}

/// Resolves one lazy `extract-to-file` action from cached buffers and index
/// entries without a full disk scan.
fn resolve_extract_action(
    input: &ExtractResolveInput<'_>,
    symbols: &[String],
    mut action: CodeAction,
) -> CodeAction {
    action.edit = resolve_extract_edit(input, symbols);
    action
}

fn resolve_extract_edit(
    input: &ExtractResolveInput<'_>,
    symbols: &[String],
) -> Option<WorkspaceEdit> {
    let current_hash = blake3::hash(input.source.as_bytes()).to_hex();
    let cfg = (current_hash.as_str() == input.expected_content_hash)
        .then(|| input.plan.resolve_extract_to_file_config().ok())??;

    let mut scoped_sources = collect_scoped_extract_sources(input, symbols, &cfg);
    let extra_kept_uses = BTreeSet::new();
    let req = ExtractFileRequest::builder()
        .source_path(input.rel_path)
        .target_path(input.target_path)
        .symbols(symbols)
        .workspace_sources(&scoped_sources)
        .extra_kept_uses(&extra_kept_uses)
        .build();
    let result = plan_extract_to_file(&req, &cfg).ok()?;
    let edit_plan = result.applicable.then_some(result.edit_plan).flatten()?;
    let blocked_by_caps = input.file_create_support == ClientFileCreateSupport::Unsupported
        && edit_plan.files.iter().any(|fp| fp.is_new_file);
    if blocked_by_caps || is_blocked_by_boundaries(input, &cfg, &mut scoped_sources, &edit_plan) {
        return None;
    }

    Some(edit_plan_to_workspace_edit(
        input.repo_root,
        &scoped_sources,
        &edit_plan,
    ))
}

fn collect_scoped_extract_sources(
    input: &ExtractResolveInput<'_>,
    symbols: &[String],
    cfg: &ExtractToFileConfig,
) -> BTreeMap<String, String> {
    let mut sources = input.open_buffers.clone();
    load_if_missing(input.repo_root, input.rel_path, &mut sources);
    load_if_missing(input.repo_root, input.target_path, &mut sources);

    if Path::new(input.target_path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rs"))
    {
        for cand in rust_parent_mod_candidates(input.target_path) {
            if sources.contains_key(&cand) || load_if_missing(input.repo_root, &cand, &mut sources)
            {
                break;
            }
        }
    }

    if cfg.update_callers {
        let source_lang = Language::detect(Path::new(input.rel_path), input.source.as_bytes());
        for entry in input.workspace_index.entries() {
            if sources.contains_key(&entry.path)
                || !same_lang_family(source_lang, &entry.lang)
                || !symbols
                    .iter()
                    .any(|sym| entry.references.binary_search(sym).is_ok())
            {
                continue;
            }
            load_if_missing(input.repo_root, &entry.path, &mut sources);
        }
    }

    sources
}

fn is_blocked_by_boundaries(
    input: &ExtractResolveInput<'_>,
    cfg: &ExtractToFileConfig,
    scoped_sources: &mut BTreeMap<String, String>,
    edit_plan: &EditPlan,
) -> bool {
    let Some(arch_cfg) = (cfg.enforce_boundaries == BoundaryEnforcement::Error)
        .then(|| ArchConfig::from_plan(input.plan).ok())
        .flatten()
        .filter(|arch_cfg| {
            !arch_cfg.layers.is_empty()
                || !arch_cfg.forbidden.is_empty()
                || !arch_cfg.independence.is_empty()
                || !arch_cfg.protected.is_empty()
                || input.plan.overrides.contains_key("architecture")
        })
    else {
        return false;
    };

    load_direct_import_neighbors(input, scoped_sources);
    simulate_extract_boundaries(scoped_sources, edit_plan, &arch_cfg)
        .is_ok_and(|res| !res.is_clean())
}

fn load_direct_import_neighbors(
    input: &ExtractResolveInput<'_>,
    sources: &mut BTreeMap<String, String>,
) {
    let mut stems = BTreeSet::new();
    for path in [input.rel_path, input.target_path] {
        if let Some(entry) = input.workspace_index.get_by_path(path) {
            for imp in &entry.imports {
                if let Some(leaf) = import_leaf_stem(imp) {
                    stems.insert(leaf);
                }
            }
        }
    }
    if stems.is_empty() {
        return;
    }
    for entry in input.workspace_index.entries() {
        if sources.contains_key(&entry.path) {
            continue;
        }
        let stem = Path::new(&entry.path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if stems.contains(stem) {
            load_if_missing(input.repo_root, &entry.path, sources);
        }
    }
}

fn import_leaf_stem(spec: &str) -> Option<String> {
    let trimmed = spec.trim().trim_matches(['"', '\'', ';']);
    let tail = trimmed.rsplit(['/', ':']).next().unwrap_or(trimmed);
    let stem = Path::new(tail)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(tail);
    (!stem.is_empty()).then(|| stem.to_owned())
}

fn load_if_missing(
    repo_root: &Path,
    rel_path: &str,
    sources: &mut BTreeMap<String, String>,
) -> bool {
    if sources.contains_key(rel_path) {
        return true;
    }
    fs::read_to_string(repo_root.join(rel_path)).is_ok_and(|text| {
        sources.insert(rel_path.to_owned(), text);
        true
    })
}

fn same_lang_family(source: Option<Language>, candidate: &LanguageId) -> bool {
    let (Some(src), Some(cand)) = (source, candidate.as_builtin()) else {
        return false;
    };
    cand == src
        || matches!(
            (src, cand),
            (
                Language::TypeScript | Language::Tsx,
                Language::TypeScript | Language::Tsx
            )
        )
}

fn rust_parent_mod_candidates(target_path: &str) -> Vec<String> {
    let norm = target_path.replace('\\', "/");
    let (crate_prefix, inside_src) = norm.rfind("/src/").map_or_else(
        || {
            norm.strip_prefix("src/")
                .map_or((String::new(), norm.as_str()), |rest| (String::new(), rest))
        },
        |idx| {
            let prefix = norm.get(..=idx).unwrap_or("").to_owned();
            let rest = norm.get(idx + "/src/".len()..).unwrap_or("");
            (prefix, rest)
        },
    );
    let without_ext = inside_src.strip_suffix(".rs").unwrap_or(inside_src);
    let mut segments: Vec<&str> = without_ext
        .split('/')
        .filter(|seg| !seg.is_empty())
        .collect();
    if segments.last().is_some_and(|last| *last == "mod") {
        let _ = segments.pop();
    }
    let Some((_, parent_segs)) = segments
        .split_last()
        .filter(|_| !matches!(segments.as_slice(), ["lib" | "main"]))
    else {
        return Vec::new();
    };
    if parent_segs.is_empty() {
        vec![
            format!("{crate_prefix}src/lib.rs"),
            format!("{crate_prefix}src/main.rs"),
        ]
    } else {
        let joined = parent_segs.join("/");
        vec![
            format!("{crate_prefix}src/{joined}.rs"),
            format!("{crate_prefix}src/{joined}/mod.rs"),
        ]
    }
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
