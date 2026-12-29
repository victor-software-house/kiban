//! Code action and formatting handlers for `LspSession`.

use std::collections::BTreeSet;

use kiban_engine::buffer::format_buffer;
use lsp_server::{Request, Response};
use serde_json::Value as JsonValue;

use super::LspSession;
use crate::lsp::{
    convert::full_document_edit,
    extract_action::{handle_code_action_request, handle_code_action_resolve_request},
    proto::{
        DocumentFormattingParams, LspTextEdit, METHOD_ARCHITECTURE_OVERVIEW,
        METHOD_CLUSTER_COMPARE, METHOD_CODE_ACTION, METHOD_CODE_ACTION_RESOLVE, METHOD_FORMATTING,
        METHOD_TRUST_STATUS, METHOD_WORKSPACE_DUPLICATES,
    },
    views::{
        ViewContext, ViewContextMut, handle_architecture_overview_request,
        handle_cluster_compare_request, handle_trust_status_request,
        handle_workspace_duplicates_request,
    },
};

const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const INTERNAL_ERROR: i32 = -32603;

impl LspSession {
    pub(super) fn handle_request(&mut self, req: Request) -> Response {
        match req.method.as_str() {
            METHOD_CODE_ACTION => handle_code_action_request(
                &self.repo_root,
                &self.plan,
                &self.documents,
                self.file_create_support,
                req,
            ),
            METHOD_CODE_ACTION_RESOLVE => handle_code_action_resolve_request(
                &self.repo_root,
                &self.plan,
                &self.documents,
                self.pool.index(),
                self.file_create_support,
                req,
            ),
            METHOD_FORMATTING => self.handle_formatting(req),
            METHOD_WORKSPACE_DUPLICATES => {
                let ctx = self.view_context();
                handle_workspace_duplicates_request(&ctx, req)
            }
            METHOD_CLUSTER_COMPARE => {
                let ctx = self.view_context();
                handle_cluster_compare_request(&ctx, req)
            }
            METHOD_ARCHITECTURE_OVERVIEW => {
                let open_paths: BTreeSet<String> = self
                    .documents
                    .values()
                    .map(|doc| doc.rel_path.clone())
                    .collect();
                let mut ctx = ViewContextMut {
                    repo_root: &self.repo_root,
                    plan: &self.plan,
                    pool: &mut self.pool,
                    duplicate_runner: self.duplicate_runner.as_ref(),
                    dynamic_grammars: self.dynamic.registry(),
                    open_paths: &open_paths,
                };
                handle_architecture_overview_request(&mut ctx, req)
            }
            METHOD_TRUST_STATUS => {
                let trust = self.trust_level();
                handle_trust_status_request(&self.plan, &self.options.grammars, trust, req)
            }
            other => Response::new_err(
                req.id,
                METHOD_NOT_FOUND,
                format!("unsupported LSP request {other}"),
            ),
        }
    }

    fn view_context(&self) -> ViewContext<'_> {
        ViewContext {
            repo_root: &self.repo_root,
            plan: &self.plan,
            pool: &self.pool,
            duplicates_enabled: self.duplicate_runner.is_some(),
        }
    }

    fn handle_formatting(&mut self, req: Request) -> Response {
        let params: DocumentFormattingParams = match serde_json::from_value(req.params) {
            Ok(parsed) => parsed,
            Err(err) => {
                return Response::new_err(req.id, INVALID_PARAMS, format!("invalid params: {err}"));
            }
        };
        let key = params.text_document.uri.as_str();
        let target = self
            .documents
            .get(key)
            .map(|doc| (doc.rel_path.clone(), doc.text.clone()))
            .filter(|(rel_path, _)| {
                !self.ignore.is_nested_ignore_path(rel_path)
                    && !self.ignore.is_ignored(&self.repo_root, rel_path)
            });
        let Some((rel_path, text)) = target else {
            return Response::new_ok(req.id, JsonValue::Null);
        };
        let trust = self.trust_level();
        let formatted = match format_buffer(
            &self.repo_root,
            &self.plan,
            &self.rules,
            &rel_path,
            &text,
            trust,
            self.options.cfg_cache_dir.as_deref(),
        ) {
            Ok(res) => res,
            Err(err) => return Response::new_err(req.id, INTERNAL_ERROR, err.to_string()),
        };
        let edits: Option<Vec<LspTextEdit>> =
            formatted.map(|next| vec![full_document_edit(&text, next)]);
        match serde_json::to_value(edits) {
            Ok(val) => Response::new_ok(req.id, val),
            Err(err) => Response::new_err(req.id, INTERNAL_ERROR, err.to_string()),
        }
    }
}
