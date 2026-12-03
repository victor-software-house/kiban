//! Stateful LSP document store, workspace trust gate, and request handlers.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use kiban_core::diagnostic::Diagnostic as KibanDiagnostic;
use kiban_core::error::KibanError;
use kiban_core::pack::BuiltinPackSource;
use kiban_core::plan::{Plan, TargetOs};
use kiban_core::trust::{TrustLevel, TrustStore};
use kiban_engine::buffer::{evaluate_buffer, format_buffer};
use kiban_engine::rules::CompiledRules;
use kiban_luau::sandbox::evaluate_plan;
use kiban_luau::worker::{LuauCheckRequest, Phase2Budget, run_luau_checks};
use lsp_server::{Connection, Message, Notification, Request, Response};
use lsp_types::notification::{
    DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, DidSaveTextDocument,
    Notification as LspNotification, PublishDiagnostics,
};
use lsp_types::request::{CodeActionRequest, Formatting, Request as LspRequest};
use lsp_types::{
    CodeActionParams, Diagnostic as LspDiagnostic, DidChangeTextDocumentParams,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    DocumentFormattingParams, PublishDiagnosticsParams, TextEdit as LspTextEdit, Uri,
};
use serde_json::Value as JsonValue;

use super::convert::{full_document_edit, quick_fix_actions, rel_path_for_uri, to_lsp_diagnostic};
use crate::cli::current_host_os;

const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const INTERNAL_ERROR: i32 = -32603;

struct OpenDocument {
    uri: Uri,
    rel_path: String,
    text: String,
    version: Option<i32>,
    diagnostics: Vec<KibanDiagnostic>,
}

pub(super) struct LspSession {
    repo_root: PathBuf,
    trust_file: Option<PathBuf>,
    cfg_cache_dir: Option<PathBuf>,
    plan: Plan,
    rules: CompiledRules,
    documents: BTreeMap<String, OpenDocument>,
}

impl LspSession {
    pub(super) fn new(
        repo_root: PathBuf,
        trust_file: Option<PathBuf>,
        cfg_cache_dir: Option<PathBuf>,
    ) -> Result<Self, KibanError> {
        let plan = load_workspace_plan(&repo_root);
        let rules = CompiledRules::from_plan(&plan)?;
        Ok(Self {
            repo_root,
            trust_file,
            cfg_cache_dir,
            plan,
            rules,
            documents: BTreeMap::new(),
        })
    }

    pub(super) fn run(&mut self, connection: &Connection) -> Result<(), KibanError> {
        for msg in &connection.receiver {
            match msg {
                Message::Request(req) => {
                    if connection
                        .handle_shutdown(&req)
                        .map_err(|err| KibanError::Eval(format!("LSP shutdown error: {err}")))?
                    {
                        return Ok(());
                    }
                    let resp = self.handle_request(req);
                    connection
                        .sender
                        .send(Message::Response(resp))
                        .map_err(|err| KibanError::Eval(format!("LSP send failed: {err}")))?;
                }
                Message::Notification(not) => {
                    self.handle_notification(connection, not)?;
                }
                Message::Response(_) => {}
            }
        }
        Ok(())
    }

    fn trust_level(&self) -> TrustLevel {
        let store = self
            .trust_file
            .as_deref()
            .map_or_else(TrustStore::load_default, TrustStore::load);
        store.level_for(&self.repo_root)
    }

    fn reload_plan(&mut self) {
        let plan = load_workspace_plan(&self.repo_root);
        if let Ok(rules) = CompiledRules::from_plan(&plan) {
            self.plan = plan;
            self.rules = rules;
        }
    }

    fn handle_request(&mut self, req: Request) -> Response {
        match req.method.as_str() {
            CodeActionRequest::METHOD => self.handle_code_action(req),
            Formatting::METHOD => self.handle_formatting(req),
            other => Response::new_err(
                req.id,
                METHOD_NOT_FOUND,
                format!("unsupported LSP request {other}"),
            ),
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
            quick_fix_actions(&doc.uri, &doc.text, &doc.diagnostics, params.range)
        });
        match serde_json::to_value(actions) {
            Ok(val) => Response::new_ok(req.id, val),
            Err(err) => Response::new_err(req.id, INTERNAL_ERROR, err.to_string()),
        }
    }

    fn handle_formatting(&self, req: Request) -> Response {
        let params: DocumentFormattingParams = match serde_json::from_value(req.params) {
            Ok(parsed) => parsed,
            Err(err) => {
                return Response::new_err(req.id, INVALID_PARAMS, format!("invalid params: {err}"));
            }
        };
        let key = params.text_document.uri.as_str();
        let Some(doc) = self.documents.get(key) else {
            return Response::new_ok(req.id, JsonValue::Null);
        };
        let trust = self.trust_level();
        let formatted = match format_buffer(
            &self.repo_root,
            &self.plan,
            &self.rules,
            &doc.rel_path,
            &doc.text,
            trust,
            self.cfg_cache_dir.as_deref(),
        ) {
            Ok(res) => res,
            Err(err) => return Response::new_err(req.id, INTERNAL_ERROR, err.to_string()),
        };
        let edits: Option<Vec<LspTextEdit>> =
            formatted.map(|next| vec![full_document_edit(&doc.text, next)]);
        match serde_json::to_value(edits) {
            Ok(val) => Response::new_ok(req.id, val),
            Err(err) => Response::new_err(req.id, INTERNAL_ERROR, err.to_string()),
        }
    }

    fn handle_notification(
        &mut self,
        connection: &Connection,
        not: Notification,
    ) -> Result<(), KibanError> {
        match not.method.as_str() {
            DidOpenTextDocument::METHOD => {
                let Ok(params) = serde_json::from_value::<DidOpenTextDocumentParams>(not.params)
                else {
                    return Ok(());
                };
                self.open_or_update(
                    connection,
                    params.text_document.uri,
                    params.text_document.text,
                    Some(params.text_document.version),
                )?;
            }
            DidChangeTextDocument::METHOD => {
                let Ok(params) = serde_json::from_value::<DidChangeTextDocumentParams>(not.params)
                else {
                    return Ok(());
                };
                if let Some(last) = params.content_changes.into_iter().last() {
                    self.open_or_update(
                        connection,
                        params.text_document.uri,
                        last.text,
                        Some(params.text_document.version),
                    )?;
                }
            }
            DidSaveTextDocument::METHOD => {
                let Ok(params) = serde_json::from_value::<DidSaveTextDocumentParams>(not.params)
                else {
                    return Ok(());
                };
                self.handle_save(connection, params)?;
            }
            DidCloseTextDocument::METHOD => {
                let Ok(params) = serde_json::from_value::<DidCloseTextDocumentParams>(not.params)
                else {
                    return Ok(());
                };
                let key = params.text_document.uri.as_str().to_owned();
                self.documents.remove(&key);
                publish_diagnostics(connection, params.text_document.uri, None, Vec::new())?;
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_save(
        &mut self,
        connection: &Connection,
        params: DidSaveTextDocumentParams,
    ) -> Result<(), KibanError> {
        let rel = rel_path_for_uri(&self.repo_root, &params.text_document.uri);
        if rel.as_deref().is_some_and(is_kiban_config_path) {
            self.reload_plan();
            let uris: Vec<(Uri, String, Option<i32>)> = self
                .documents
                .values()
                .map(|doc| (doc.uri.clone(), doc.text.clone(), doc.version))
                .collect();
            for (uri, text, version) in uris {
                self.open_or_update(connection, uri, text, version)?;
            }
            return Ok(());
        }

        let key = params.text_document.uri.as_str().to_owned();
        let next_text = params.text.or_else(|| {
            rel.as_deref()
                .and_then(|path| fs::read_to_string(self.repo_root.join(path)).ok())
        });
        let version = self.documents.get(&key).and_then(|doc| doc.version);
        if let Some(text) = next_text {
            self.open_or_update(connection, params.text_document.uri, text, version)?;
        }
        Ok(())
    }

    fn open_or_update(
        &mut self,
        connection: &Connection,
        uri: Uri,
        text: String,
        version: Option<i32>,
    ) -> Result<(), KibanError> {
        let Some(rel_path) = rel_path_for_uri(&self.repo_root, &uri) else {
            return Ok(());
        };
        let trust = self.trust_level();
        let mut diags = evaluate_buffer(
            &self.repo_root,
            &self.plan,
            &self.rules,
            &rel_path,
            &text,
            &[],
            trust,
            self.cfg_cache_dir.as_deref(),
        )
        .unwrap_or_default();

        if trust == TrustLevel::Trusted {
            diags.extend(self.run_trusted_luau_callbacks(&rel_path));
        }

        let lsp_diags = diags
            .iter()
            .filter_map(|diag| to_lsp_diagnostic(&text, diag))
            .collect();

        let key = uri.as_str().to_owned();
        self.documents.insert(
            key,
            OpenDocument {
                uri: uri.clone(),
                rel_path,
                text,
                version,
                diagnostics: diags,
            },
        );
        publish_diagnostics(connection, uri, version, lsp_diags)
    }

    fn run_trusted_luau_callbacks(&self, rel_path: &str) -> Vec<KibanDiagnostic> {
        let host_os = current_host_os();
        let check_ids = active_callback_ids(&self.plan, host_os);
        if check_ids.is_empty() {
            return Vec::new();
        }
        let repo_files = vec![rel_path.to_owned()];
        let Ok(all) = run_luau_checks(&LuauCheckRequest {
            repo_root: &self.repo_root,
            plan: &self.plan,
            pack_source: &BuiltinPackSource,
            check_ids: &check_ids,
            repo_files: &repo_files,
            budget: Phase2Budget::default(),
        }) else {
            return Vec::new();
        };
        all.into_iter()
            .filter(|diag| diag.path == rel_path)
            .collect()
    }
}

fn active_callback_ids(plan: &Plan, host_os: Option<TargetOs>) -> Vec<String> {
    plan.checks
        .iter()
        .filter(|check| check.has_run && !plan.disabled.contains(&check.id))
        .filter(|check| match (check.os, host_os) {
            (Some(check_os), Some(current)) => check_os == current,
            (None, _) | (_, None) => true,
        })
        .map(|check| check.id.clone())
        .collect()
}

fn publish_diagnostics(
    connection: &Connection,
    uri: Uri,
    version: Option<i32>,
    diagnostics: Vec<LspDiagnostic>,
) -> Result<(), KibanError> {
    let params = PublishDiagnosticsParams {
        uri,
        diagnostics,
        version,
    };
    let encoded = serde_json::to_value(params)
        .map_err(|err| KibanError::Eval(format!("failed to encode publishDiagnostics: {err}")))?;
    let note = Notification::new(PublishDiagnostics::METHOD.to_owned(), encoded);
    connection
        .sender
        .send(Message::Notification(note))
        .map_err(|err| KibanError::Eval(format!("LSP notify failed: {err}")))
}

fn load_workspace_plan(repo_root: &Path) -> Plan {
    evaluate_plan(repo_root, &BuiltinPackSource).unwrap_or_default()
}

fn is_kiban_config_path(rel_path: &str) -> bool {
    rel_path == "kiban.luau" || rel_path == ".luaurc" || rel_path.starts_with(".kiban/")
}
