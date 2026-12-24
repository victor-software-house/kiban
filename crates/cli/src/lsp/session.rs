//! Live LSP loop for open files, peer sync, and trust checks.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime};

use kiban_core::diagnostic::{Diagnostic as KibanDiagnostic, sort_diagnostics};
use kiban_core::error::KibanError;
use kiban_core::pack::CompositePackSource;
use kiban_core::plan::{LspPolicyConfig, Plan, TargetOs};
use kiban_core::trust::{TrustLevel, TrustStore, default_trust_file};
use kiban_engine::adapters::run_adapters_on_buffer;
use kiban_engine::buffer::{evaluate_in_process_buffer, format_buffer};
use kiban_engine::duplicates::DuplicateRunner;
use kiban_engine::rules::CompiledRules;
use kiban_luau::sandbox::evaluate_plan;
use kiban_luau::worker::{LuauCheckRequest, Phase2Budget, run_luau_checks};
use lsp_server::{Connection, Message, Notification, Request, Response};
use serde_json::Value as JsonValue;

use super::bridge::SessionLspBridge;
use super::convert::{
    full_document_edit, path_to_uri, quick_fix_actions, rel_path_for_uri, resolve_code_action,
    to_lsp_diagnostic,
};
use super::proto::{
    CodeAction, CodeActionParams, DidChangeTextDocumentParams, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, DidSaveTextDocumentParams, DocumentFormattingParams, LspDiagnostic,
    LspTextEdit, METHOD_CODE_ACTION, METHOD_CODE_ACTION_RESOLVE, METHOD_DID_CHANGE,
    METHOD_DID_CLOSE, METHOD_DID_OPEN, METHOD_DID_SAVE, METHOD_FORMATTING,
    METHOD_PUBLISH_DIAGNOSTICS, PublishDiagnosticsParams, Uri,
};
use super::workspace::{SyntaxErrorPolicy, WarmupSnapshot, WorkspacePool, spawn_warmup};
use crate::cli::current_host_os;

const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const INTERNAL_ERROR: i32 = -32603;
const DUPLICATES_RULE_ID: &str = "duplicates";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EvalMode {
    FastOnChange,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrustStamp {
    modified: SystemTime,
    len: u64,
    #[cfg(unix)]
    ino: u64,
}

struct CachedTrust {
    stamp: Option<TrustStamp>,
    store: TrustStore,
}

impl CachedTrust {
    fn load(path: Option<&Path>) -> Self {
        let stamp = path.and_then(read_trust_stamp);
        let store = match (path, stamp) {
            (Some(file), Some(_)) => TrustStore::load(file),
            _ => TrustStore::new(),
        };
        Self { stamp, store }
    }
}

struct OpenDocument {
    uri: Uri,
    rel_path: String,
    text: String,
    version: Option<i32>,
    local_diagnostics: Vec<KibanDiagnostic>,
    peer_diagnostics: Vec<KibanDiagnostic>,
    external_diagnostics: Vec<KibanDiagnostic>,
    diagnostics: Vec<KibanDiagnostic>,
    last_published: Option<Vec<LspDiagnostic>>,
    had_syntax_error: bool,
}

pub(super) struct LspSession {
    repo_root: PathBuf,
    trust_file: Option<PathBuf>,
    cached_trust: CachedTrust,
    cfg_cache_dir: Option<PathBuf>,
    cli_debounce_ms: Option<u64>,
    cli_skip_peers_on_syntax_error: Option<bool>,
    pack_source: CompositePackSource,
    plan: Plan,
    rules: CompiledRules,
    duplicate_runner: Option<DuplicateRunner>,
    lsp_policy: LspPolicyConfig,
    documents: BTreeMap<String, OpenDocument>,
    pool: WorkspacePool,
    warmup_rx: Option<Receiver<WarmupSnapshot>>,
    pending_peer_deadline: Option<Instant>,
    published_closed_peers: BTreeMap<String, Vec<LspDiagnostic>>,
    lsp_bridge: SessionLspBridge,
}

impl LspSession {
    pub(super) fn new(
        repo_root: PathBuf,
        trust_file: Option<PathBuf>,
        cfg_cache_dir: Option<PathBuf>,
        cli_debounce_ms: Option<u64>,
        cli_skip_peers_on_syntax_error: Option<bool>,
    ) -> Result<Self, KibanError> {
        let (pack_source, plan) = load_workspace_plan(&repo_root);
        let rules = CompiledRules::from_plan(&plan)?;
        let duplicate_runner = DuplicateRunner::from_plan(&plan, &[])?;
        let lsp_policy = resolve_lsp_policy(&plan, cli_debounce_ms, cli_skip_peers_on_syntax_error);
        let trust_path = trust_file.clone().or_else(default_trust_file);
        let cached_trust = CachedTrust::load(trust_path.as_deref());
        let warmup_rx = Some(spawn_warmup(repo_root.clone(), plan.clone()));
        Ok(Self {
            repo_root,
            trust_file,
            cached_trust,
            cfg_cache_dir,
            cli_debounce_ms,
            cli_skip_peers_on_syntax_error,
            pack_source,
            plan,
            rules,
            duplicate_runner,
            lsp_policy,
            documents: BTreeMap::new(),
            pool: WorkspacePool::new(),
            warmup_rx,
            pending_peer_deadline: None,
            published_closed_peers: BTreeMap::new(),
            lsp_bridge: SessionLspBridge::default(),
        })
    }

    pub(super) fn run(&mut self, connection: &Connection) -> Result<(), KibanError> {
        loop {
            if self.poll_warmup(connection)? {
                continue;
            }
            if let Some(deadline) = self.pending_peer_deadline
                && Instant::now() >= deadline
            {
                self.pending_peer_deadline = None;
                self.refresh_cross_file_peers(connection)?;
                continue;
            }
            let wait = self.next_poll_timeout();
            let recv_result = match wait {
                Some(timeout) => match connection.receiver.recv_timeout(timeout) {
                    Ok(msg) => Some(msg),
                    Err(err) if err.is_timeout() => continue,
                    Err(_) => return Ok(()),
                },
                None => connection.receiver.recv().ok(),
            };
            let Some(msg) = recv_result else {
                return Ok(());
            };
            if self.handle_message(connection, msg)? {
                return Ok(());
            }
        }
    }

    fn poll_warmup(&mut self, connection: &Connection) -> Result<bool, KibanError> {
        let Some(rx) = self.warmup_rx.as_ref() else {
            return Ok(false);
        };
        match rx.try_recv() {
            Ok(snapshot) => {
                self.warmup_rx = None;
                let open_paths: BTreeSet<String> = self
                    .documents
                    .values()
                    .map(|doc| doc.rel_path.clone())
                    .collect();
                self.pool.apply_warmup(snapshot, &open_paths);
                self.refresh_cross_file_peers(connection)?;
                Ok(true)
            }
            Err(TryRecvError::Disconnected) => {
                self.warmup_rx = None;
                Ok(false)
            }
            Err(TryRecvError::Empty) => Ok(false),
        }
    }

    fn next_poll_timeout(&self) -> Option<Duration> {
        let debounce = self
            .pending_peer_deadline
            .map(|deadline| deadline.saturating_duration_since(Instant::now()));
        let warmup = self.warmup_rx.as_ref().map(|_| Duration::from_millis(20));
        match (debounce, warmup) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    fn handle_message(
        &mut self,
        connection: &Connection,
        msg: Message,
    ) -> Result<bool, KibanError> {
        match msg {
            Message::Request(req) => {
                if connection
                    .handle_shutdown(&req)
                    .map_err(|err| KibanError::Eval(format!("LSP shutdown error: {err}")))?
                {
                    return Ok(true);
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
        Ok(false)
    }

    fn trust_level(&mut self) -> TrustLevel {
        let path = self.trust_file.clone().or_else(default_trust_file);
        let stamp = path.as_deref().and_then(read_trust_stamp);
        if stamp != self.cached_trust.stamp {
            self.cached_trust = CachedTrust::load(path.as_deref());
        }
        self.cached_trust.store.level_for(&self.repo_root)
    }

    fn reload_plan(&mut self) {
        let (pack_source, plan) = load_workspace_plan(&self.repo_root);
        if let Ok(rules) = CompiledRules::from_plan(&plan) {
            self.duplicate_runner = DuplicateRunner::from_plan(&plan, &[]).ok().flatten();
            self.lsp_policy = resolve_lsp_policy(
                &plan,
                self.cli_debounce_ms,
                self.cli_skip_peers_on_syntax_error,
            );
            self.pack_source = pack_source;
            self.plan = plan.clone();
            self.lsp_bridge.reset();
            self.rules = rules;
            self.pool = WorkspacePool::new();
            for doc in self.documents.values() {
                let _ = self.pool.update_buffer(
                    &self.plan,
                    self.duplicate_runner.as_ref(),
                    &doc.rel_path,
                    &doc.text,
                    SyntaxErrorPolicy::IncludePeers,
                );
            }
            self.warmup_rx = Some(spawn_warmup(self.repo_root.clone(), plan));
        }
    }

    fn handle_request(&mut self, req: Request) -> Response {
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
                |doc| {
                    resolve_code_action(
                        &doc.rel_path,
                        &doc.uri,
                        &doc.text,
                        &doc.diagnostics,
                        action.clone(),
                    )
                },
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
        let Some((rel_path, text)) = self
            .documents
            .get(key)
            .map(|doc| (doc.rel_path.clone(), doc.text.clone()))
        else {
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
            self.cfg_cache_dir.as_deref(),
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

    fn handle_notification(
        &mut self,
        connection: &Connection,
        not: Notification,
    ) -> Result<(), KibanError> {
        match not.method.as_str() {
            METHOD_DID_OPEN => {
                let Ok(params) = serde_json::from_value::<DidOpenTextDocumentParams>(not.params)
                else {
                    return Ok(());
                };
                self.open_or_update(
                    connection,
                    params.text_document.uri,
                    params.text_document.text,
                    Some(params.text_document.version),
                    EvalMode::Full,
                )?;
            }
            METHOD_DID_CHANGE => {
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
                        EvalMode::FastOnChange,
                    )?;
                }
            }
            METHOD_DID_SAVE => {
                let Ok(params) = serde_json::from_value::<DidSaveTextDocumentParams>(not.params)
                else {
                    return Ok(());
                };
                self.handle_save(connection, params)?;
            }
            METHOD_DID_CLOSE => {
                let Ok(params) = serde_json::from_value::<DidCloseTextDocumentParams>(not.params)
                else {
                    return Ok(());
                };
                let key = params.text_document.uri.as_str().to_owned();
                if let Some(closed) = self.documents.remove(&key) {
                    self.pool.reload_from_disk(
                        &self.repo_root,
                        &self.plan,
                        self.duplicate_runner.as_ref(),
                        &closed.rel_path,
                    );
                }
                publish_diagnostics(connection, params.text_document.uri, None, Vec::new())?;
                if self.duplicate_runner.is_some() {
                    let delay = Duration::from_millis(self.lsp_policy.debounce_ms);
                    self.pending_peer_deadline = Some(Instant::now() + delay);
                }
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
                self.open_or_update(connection, uri, text, version, EvalMode::Full)?;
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
            self.open_or_update(
                connection,
                params.text_document.uri,
                text,
                version,
                EvalMode::Full,
            )?;
        }
        Ok(())
    }

    fn open_or_update(
        &mut self,
        connection: &Connection,
        uri: Uri,
        text: String,
        version: Option<i32>,
        mode: EvalMode,
    ) -> Result<(), KibanError> {
        let Some(rel_path) = rel_path_for_uri(&self.repo_root, &uri) else {
            return Ok(());
        };
        let key = uri.as_str().to_owned();
        let mut local_diags = evaluate_in_process_buffer(
            &self.repo_root,
            &self.plan,
            &self.rules,
            &rel_path,
            &text,
            &[],
        )
        .unwrap_or_default();

        let skip_policy = if self.lsp_policy.skip_peers_on_syntax_error {
            SyntaxErrorPolicy::SkipPeers
        } else {
            SyntaxErrorPolicy::IncludePeers
        };
        let idx_outcome = self.pool.update_buffer(
            &self.plan,
            self.duplicate_runner.as_ref(),
            &rel_path,
            &text,
            skip_policy,
        );
        let prev_doc = self.documents.get(&key);
        let prev_peer_diags = prev_doc.map_or_else(Vec::new, |doc| doc.peer_diagnostics.clone());
        let prev_had_syntax_error = prev_doc.is_some_and(|doc| doc.had_syntax_error);
        let has_syntax_error = idx_outcome.is_some_and(|out| out.has_syntax_error);
        let dup_changed = idx_outcome.is_some_and(|out| out.delta.dup_changed);

        // Drop local clone hits once peer checks take over.
        let use_workspace_clones = self.duplicate_runner.is_some()
            && (self.pool.is_warmed() || self.documents.len() > 1 || !prev_peer_diags.is_empty());
        if use_workspace_clones {
            local_diags.retain(|diag| diag.rule_id != DUPLICATES_RULE_ID);
        }

        let external = self.collect_external_diagnostics(mode, &key, &rel_path, &text);

        let mut merged = local_diags.clone();
        if use_workspace_clones {
            merged.extend(prev_peer_diags.iter().cloned());
        }
        merged.extend(external.iter().cloned());
        sort_diagnostics(&mut merged);

        let lsp_diags: Vec<LspDiagnostic> = merged
            .iter()
            .filter_map(|diag| to_lsp_diagnostic(&self.repo_root, &text, diag))
            .collect();

        self.documents.insert(
            key,
            OpenDocument {
                uri: uri.clone(),
                rel_path,
                text,
                version,
                local_diagnostics: local_diags,
                peer_diagnostics: prev_peer_diags,
                external_diagnostics: external,
                diagnostics: merged,
                last_published: Some(lsp_diags.clone()),
                had_syntax_error: has_syntax_error,
            },
        );
        publish_diagnostics(connection, uri, version, lsp_diags)?;

        let syntax_recovered = prev_had_syntax_error && !has_syntax_error;
        let skip_peer_now = has_syntax_error && self.lsp_policy.skip_peers_on_syntax_error;
        if !skip_peer_now && self.duplicate_runner.is_some() {
            let should_schedule = match mode {
                EvalMode::Full => true,
                EvalMode::FastOnChange => dup_changed || syntax_recovered,
            };
            if should_schedule {
                let delay = Duration::from_millis(self.lsp_policy.debounce_ms);
                self.pending_peer_deadline = Some(Instant::now() + delay);
            }
        }
        Ok(())
    }

    fn collect_external_diagnostics(
        &mut self,
        mode: EvalMode,
        key: &str,
        rel_path: &str,
        text: &str,
    ) -> Vec<KibanDiagnostic> {
        match mode {
            EvalMode::Full => {
                let trust = self.trust_level();
                let mut ext = run_adapters_on_buffer(
                    &self.repo_root,
                    &self.plan,
                    rel_path,
                    text,
                    &[],
                    trust,
                    self.cfg_cache_dir.as_deref(),
                )
                .unwrap_or_default();
                if trust == TrustLevel::Trusted {
                    ext.extend(self.run_trusted_luau_callbacks(rel_path));
                }
                ext.extend(self.lsp_bridge.pull_diagnostics(
                    &self.repo_root,
                    &self.plan,
                    trust,
                    rel_path,
                    text,
                ));
                ext
            }
            EvalMode::FastOnChange => self.documents.get(key).map_or_else(Vec::new, |doc| {
                doc.external_diagnostics
                    .iter()
                    .cloned()
                    .map(|mut diag| {
                        diag.fix = None;
                        diag
                    })
                    .collect()
            }),
        }
    }

    fn refresh_cross_file_peers(&mut self, connection: &Connection) -> Result<(), KibanError> {
        let Some(runner) = self.duplicate_runner.as_ref() else {
            return Ok(());
        };
        let mut clones_by_path = self.pool.detect_peer_clones(&self.repo_root, runner);
        let open_paths: BTreeSet<String> = self
            .documents
            .values()
            .map(|doc| doc.rel_path.clone())
            .collect();

        for doc in self.documents.values_mut() {
            let next_peers = clones_by_path.remove(&doc.rel_path).unwrap_or_default();
            doc.peer_diagnostics = next_peers;
            doc.local_diagnostics
                .retain(|diag| diag.rule_id != DUPLICATES_RULE_ID);
            let mut merged = doc.local_diagnostics.clone();
            merged.extend(doc.peer_diagnostics.iter().cloned());
            merged.extend(doc.external_diagnostics.iter().cloned());
            sort_diagnostics(&mut merged);
            let lsp_diags: Vec<LspDiagnostic> = merged
                .iter()
                .filter_map(|diag| to_lsp_diagnostic(&self.repo_root, &doc.text, diag))
                .collect();
            doc.diagnostics = merged;
            if doc.last_published.as_ref() != Some(&lsp_diags) {
                doc.last_published = Some(lsp_diags.clone());
                publish_diagnostics(connection, doc.uri.clone(), doc.version, lsp_diags)?;
            }
        }

        // Send or clear peer clone hits for closed files linked to open files.
        let mut next_closed: BTreeMap<String, Vec<LspDiagnostic>> = BTreeMap::new();
        for (peer_path, peer_diags) in clones_by_path {
            if open_paths.contains(&peer_path) {
                continue;
            }
            let touches_open = peer_diags.iter().any(|diag| {
                diag.related
                    .iter()
                    .any(|rel| open_paths.contains(&rel.path))
            });
            if !touches_open {
                continue;
            }
            let source = fs::read_to_string(self.repo_root.join(&peer_path)).unwrap_or_default();
            let lsp_diags: Vec<LspDiagnostic> = peer_diags
                .iter()
                .filter_map(|diag| to_lsp_diagnostic(&self.repo_root, &source, diag))
                .collect();
            if !lsp_diags.is_empty() {
                next_closed.insert(peer_path, lsp_diags);
            }
        }

        let stale_closed: Vec<String> = self
            .published_closed_peers
            .keys()
            .filter(|path| !next_closed.contains_key(*path))
            .cloned()
            .collect();
        for stale_path in stale_closed {
            self.published_closed_peers.remove(&stale_path);
            if open_paths.contains(&stale_path) {
                continue;
            }
            let uri = path_to_uri(&self.repo_root, &stale_path);
            publish_diagnostics(connection, uri, None, Vec::new())?;
        }
        for (peer_path, lsp_diags) in next_closed {
            if self.published_closed_peers.get(&peer_path) != Some(&lsp_diags) {
                let uri = path_to_uri(&self.repo_root, &peer_path);
                self.published_closed_peers
                    .insert(peer_path, lsp_diags.clone());
                publish_diagnostics(connection, uri, None, lsp_diags)?;
            }
        }
        Ok(())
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
            pack_source: &self.pack_source,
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

fn resolve_lsp_policy(
    plan: &Plan,
    cli_debounce_ms: Option<u64>,
    cli_skip_peers_on_syntax_error: Option<bool>,
) -> LspPolicyConfig {
    let mut cfg = plan.resolve_lsp_policy();
    if let Some(ms) = cli_debounce_ms {
        cfg.debounce_ms = ms;
    }
    if let Some(skip) = cli_skip_peers_on_syntax_error {
        cfg.skip_peers_on_syntax_error = skip;
    }
    cfg
}

fn active_callback_ids(plan: &Plan, host_os: Option<TargetOs>) -> Vec<String> {
    plan.active_callback_checks(host_os)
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
    let note = Notification::new(METHOD_PUBLISH_DIAGNOSTICS.to_owned(), encoded);
    connection
        .sender
        .send(Message::Notification(note))
        .map_err(|err| KibanError::Eval(format!("LSP notify failed: {err}")))
}

fn load_workspace_plan(repo_root: &Path) -> (CompositePackSource, Plan) {
    let pack_source = CompositePackSource::for_repo(repo_root);
    let plan = evaluate_plan(repo_root, &pack_source).unwrap_or_default();
    (pack_source, plan)
}

fn is_kiban_config_path(rel_path: &str) -> bool {
    rel_path == "kiban.luau"
        || rel_path == ".config/kiban.luau"
        || rel_path == ".luaurc"
        || rel_path.starts_with(".kiban/")
        || rel_path.starts_with(".config/kiban/")
        || rel_path.starts_with(".pm/kiban/")
}

fn read_trust_stamp(path: &Path) -> Option<TrustStamp> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Some(TrustStamp {
            modified,
            len: meta.len(),
            ino: meta.ino(),
        })
    }
    #[cfg(not(unix))]
    {
        Some(TrustStamp {
            modified,
            len: meta.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::is_kiban_config_path;

    #[rstest]
    #[case::root("kiban.luau", true)]
    #[case::dot_config_file(".config/kiban.luau", true)]
    #[case::dir(".kiban/init.luau", true)]
    #[case::dot_config_dir(".config/kiban/init.luau", true)]
    #[case::pm(".pm/kiban/a/init.luau", true)]
    #[case::luaurc(".luaurc", true)]
    #[case::source("src/lib.rs", false)]
    fn config_path_matching(#[case] path: &str, #[case] expected: bool) {
        assert_eq!(is_kiban_config_path(path), expected);
    }
}
