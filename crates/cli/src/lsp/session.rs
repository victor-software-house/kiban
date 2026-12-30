//! Live LSP loop for open files, peer sync, and trust checks.

mod documents;
mod eval;
mod requests;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant},
};

use kiban_core::{
    diagnostic::Diagnostic as KibanDiagnostic,
    error::KibanError,
    pack::CompositePackSource,
    plan::{LspPolicyConfig, Plan},
    trust::{TrustLevel, default_trust_file},
};
use kiban_engine::{duplicates::DuplicateRunner, rules::CompiledRules};
use lsp_server::{Connection, Message, Notification};

use super::{
    LspOptions,
    bridge::SessionLspBridge,
    ignore::LspIgnoreState,
    proto::{
        ClientFileCreateSupport, DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
        DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
        LspDiagnostic, METHOD_DID_CHANGE, METHOD_DID_CHANGE_WATCHED_FILES, METHOD_DID_CLOSE,
        METHOD_DID_OPEN, METHOD_DID_SAVE, Uri, WorkspaceStateTopic,
    },
    task_queue::LspTaskQueueState,
    trust::{
        CachedTrust, LspDynamicGrammars, load_workspace_plan, publish_workspace_state_changed,
        resolve_lsp_policy,
    },
    workspace::{WarmupSnapshot, WorkspacePool, spawn_warmup},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EvalMode {
    FastOnChange,
    Full,
}

pub(super) struct OpenDocument {
    pub(super) uri: Uri,
    pub(super) rel_path: String,
    pub(super) text: String,
    version: Option<i32>,
    local_diagnostics: Vec<KibanDiagnostic>,
    peer_diagnostics: Vec<KibanDiagnostic>,
    external_diagnostics: Vec<KibanDiagnostic>,
    pub(super) diagnostics: Vec<KibanDiagnostic>,
    last_published: Option<Vec<LspDiagnostic>>,
    had_syntax_error: bool,
}

impl OpenDocument {
    fn static_doc(
        uri: Uri,
        rel_path: String,
        text: String,
        version: Option<i32>,
        diagnostics: Vec<KibanDiagnostic>,
        lsp_diags: Vec<LspDiagnostic>,
    ) -> Self {
        Self {
            uri,
            rel_path,
            text,
            version,
            local_diagnostics: diagnostics.clone(),
            peer_diagnostics: Vec::new(),
            external_diagnostics: Vec::new(),
            diagnostics,
            last_published: Some(lsp_diags),
            had_syntax_error: false,
        }
    }
}

enum DocumentRole {
    TaskSource,
    NestedIgnore,
    Ignored,
    Active,
}

pub(super) struct LspSession {
    repo_root: PathBuf,
    options: LspOptions,
    cached_trust: CachedTrust,
    pack_source: CompositePackSource,
    plan: Plan,
    ignore: LspIgnoreState,
    task_queue: LspTaskQueueState,
    dynamic: LspDynamicGrammars,
    rules: CompiledRules,
    duplicate_runner: Option<DuplicateRunner>,
    lsp_policy: LspPolicyConfig,
    documents: BTreeMap<String, OpenDocument>,
    pool: WorkspacePool,
    warmup_rx: Option<Receiver<WarmupSnapshot>>,
    pending_peer_deadline: Option<Instant>,
    pending_arch_notify: bool,
    published_closed_peers: BTreeMap<String, Vec<LspDiagnostic>>,
    lsp_bridge: SessionLspBridge,
    file_create_support: ClientFileCreateSupport,
    state_revision: u64,
}

impl LspSession {
    pub(super) fn new(
        repo_root: PathBuf,
        options: &LspOptions,
        file_create_support: ClientFileCreateSupport,
    ) -> Result<Self, KibanError> {
        let (pack_source, plan) = load_workspace_plan(&repo_root, &options.nested_ignore);
        let ignore = LspIgnoreState::from_plan(&plan, options.nested_ignore.clone());
        let task_queue = LspTaskQueueState::from_plan(&plan, options.task_queue.clone());
        let trust_path = options.trust_file.clone().or_else(default_trust_file);
        let mut cached_trust = CachedTrust::load(trust_path.as_deref());
        let trust = cached_trust.level_for(options.trust_file.as_deref(), &repo_root);
        let dynamic = LspDynamicGrammars::load(&repo_root, &plan, &options.grammars, trust);
        let rules = CompiledRules::from_plan_with_grammars(&plan, dynamic.registry())?;
        let duplicate_runner = DuplicateRunner::from_plan(&plan, &[])?;
        let lsp_policy = resolve_lsp_policy(
            &plan,
            options.flags.debounce_ms,
            options.flags.no_skip_peers_on_syntax_error.then_some(false),
        );
        let warmup_rx = Some(spawn_warmup(
            repo_root.clone(),
            plan.clone(),
            dynamic.registry().clone(),
        ));
        Ok(Self {
            repo_root,
            options: options.clone(),
            cached_trust,
            pack_source,
            plan,
            ignore,
            task_queue,
            dynamic,
            rules,
            duplicate_runner,
            lsp_policy,
            documents: BTreeMap::new(),
            pool: WorkspacePool::new(),
            warmup_rx,
            pending_peer_deadline: None,
            pending_arch_notify: false,
            published_closed_peers: BTreeMap::new(),
            lsp_bridge: SessionLspBridge::default(),
            file_create_support,
            state_revision: 0,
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
                if self.pending_arch_notify {
                    self.pending_arch_notify = false;
                    self.notify_state_changed(connection, WorkspaceStateTopic::Architecture)?;
                }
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
            match recv_result {
                None => return Ok(()),
                Some(msg) => {
                    if self.handle_message(connection, msg)? {
                        return Ok(());
                    }
                }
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
                self.notify_state_changed(connection, WorkspaceStateTopic::Duplicates)?;
                self.notify_state_changed(connection, WorkspaceStateTopic::Architecture)?;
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
                    .map_err(|err| KibanError::lsp("shutdown", err))?
                {
                    return Ok(true);
                }
                let resp = self.handle_request(req);
                connection
                    .sender
                    .send(Message::Response(resp))
                    .map_err(|err| KibanError::lsp("send", err))?;
            }
            Message::Notification(not) => {
                self.handle_notification(connection, not)?;
            }
            Message::Response(_) => {}
        }
        Ok(false)
    }

    pub(super) fn trust_level(&mut self) -> TrustLevel {
        self.cached_trust
            .level_for(self.options.trust_file.as_deref(), &self.repo_root)
    }

    pub(super) fn notify_state_changed(
        &mut self,
        connection: &Connection,
        kind: WorkspaceStateTopic,
    ) -> Result<(), KibanError> {
        self.state_revision = self.state_revision.saturating_add(1);
        publish_workspace_state_changed(connection, kind, self.state_revision)
    }

    fn reload_plan(&mut self) {
        let (pack_source, plan) = load_workspace_plan(&self.repo_root, self.ignore.cli_override());
        let trust = self.trust_level();
        let dynamic =
            LspDynamicGrammars::load(&self.repo_root, &plan, &self.options.grammars, trust);
        if let Ok(rules) = CompiledRules::from_plan_with_grammars(&plan, dynamic.registry()) {
            self.duplicate_runner = DuplicateRunner::from_plan(&plan, &[]).ok().flatten();
            self.lsp_policy = resolve_lsp_policy(
                &plan,
                self.options.flags.debounce_ms,
                self.options
                    .flags
                    .no_skip_peers_on_syntax_error
                    .then_some(false),
            );
            self.pack_source = pack_source;
            self.plan = plan;
            self.ignore.rebuild(&self.plan);
            self.task_queue.rebuild(&self.plan);
            self.dynamic = dynamic;
            self.lsp_bridge.reset();
            self.rules = rules;
            self.pool = WorkspacePool::new();
            self.pending_arch_notify = false;
            self.reindex_open_documents();
            self.schedule_warmup();
        }
    }

    fn schedule_warmup(&mut self) {
        self.warmup_rx = Some(spawn_warmup(
            self.repo_root.clone(),
            self.plan.clone(),
            self.dynamic.registry().clone(),
        ));
    }

    fn sync_dynamic_trust(&mut self) -> bool {
        let trust = self.trust_level();
        if self.dynamic.trust_matches(trust) {
            return false;
        }
        let dynamic =
            LspDynamicGrammars::load(&self.repo_root, &self.plan, &self.options.grammars, trust);
        if let Ok(rules) = CompiledRules::from_plan_with_grammars(&self.plan, dynamic.registry()) {
            self.rules = rules;
        }
        self.dynamic = dynamic;
        self.pool.retry_skipped_files();
        self.reindex_open_documents();
        self.schedule_warmup();
        true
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
                self.handle_close(connection, params)?;
            }
            METHOD_DID_CHANGE_WATCHED_FILES => {
                let Ok(params) = serde_json::from_value::<DidChangeWatchedFilesParams>(not.params)
                else {
                    return Ok(());
                };
                self.handle_watched_files_changed(connection, params)?;
            }
            _ => {}
        }
        Ok(())
    }
}
