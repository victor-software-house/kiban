//! Code action and formatting handlers for `LspSession`.

use kiban_engine::buffer::format_buffer;
use lsp_server::{Request, Response};
use serde_json::Value as JsonValue;

use super::LspSession;
use crate::lsp::{
    convert::{full_document_edit, quick_fix_actions, resolve_code_action},
    proto::{
        CodeAction, CodeActionParams, DocumentFormattingParams, LspTextEdit, METHOD_CODE_ACTION,
        METHOD_CODE_ACTION_RESOLVE, METHOD_FORMATTING,
    },
};

const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const INTERNAL_ERROR: i32 = -32603;

impl LspSession {
    pub(super) fn handle_request(&mut self, req: Request) -> Response {
        match req.method.as_str() {
            METHOD_CODE_ACTION => self.handle_code_action(req),
            METHOD_CODE_ACTION_RESOLVE => self.handle_code_action_resolve(req),
            METHOD_FORMATTING => self.handle_formatting(req),
            other => Response::new_err(
                req.id,
                METHOD_NOT_FOUND,
                format!("unsupported LSP request {other}"),
            ),
        }
    }

    fn handle_code_action_resolve(&self, req: Request) -> Response {
        let action: CodeAction = match serde_json::from_value(req.params) {
            Ok(parsed) => parsed,
            Err(err) => {
                return Response::new_err(req.id, INVALID_PARAMS, format!("invalid params: {err}"));
            }
        };
        let resolved = action
            .resolve_token
            .as_ref()
            .and_then(|token| self.documents.get(token.uri.as_str()))
            .map_or_else(
                || action.clone(),
                |doc| resolve_code_action(&doc.uri, &doc.text, &doc.diagnostics, action.clone()),
            );
        match serde_json::to_value(resolved) {
            Ok(val) => Response::new_ok(req.id, val),
            Err(err) => Response::new_err(req.id, INTERNAL_ERROR, err.to_string()),
        }
    }

    fn handle_code_action(&self, req: Request) -> Response {
        let params: CodeActionParams = match serde_json::from_value(req.params) {
            Ok(parsed) => parsed,
            Err(err) => {
                return Response::new_err(req.id, INVALID_PARAMS, format!("invalid params: {err}"));
            }
        };
        let key = params.text_document.uri.as_str();
        let actions = self.documents.get(key).map_or_else(Vec::new, |doc| {
            quick_fix_actions(
                &self.repo_root,
                &doc.uri,
                &doc.text,
                &doc.diagnostics,
                params.range,
            )
        });
        match serde_json::to_value(actions) {
            Ok(val) => Response::new_ok(req.id, val),
            Err(err) => Response::new_err(req.id, INTERNAL_ERROR, err.to_string()),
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
