//! Live LSP loop for open files, peer sync, and trust checks.

mod documents;
mod requests;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant},
};

use kiban_arch::StubEdgeCache;
use kiban_core::{
    diagnostic::{Diagnostic as KibanDiagnostic, sort_diagnostics},
    error::KibanError,
    pack::CompositePackSource,
    plan::{LspPolicyConfig, Plan},
    trust::{TrustLevel, default_trust_file},
};
use kiban_engine::{
    adapters::run_adapters_on_buffer, buffer::evaluate_in_process_buffer_with_grammars,
    duplicates::DuplicateRunner, rules::CompiledRules,
};
use kiban_luau::worker::{LuauCheckRequest, Phase2Budget, run_luau_checks};
use lsp_server::{Connection, Message, Notification};

use self::documents::TaskEditTrigger;
use super::{
    LspOptions,
    bridge::SessionLspBridge,
    convert::{path_to_uri, rel_path_for_uri, to_lsp_diagnostic},
    ignore::LspIgnoreState,
    proto::{
        ClientFileCreateSupport, DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
        DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
        LspDiagnostic, METHOD_DID_CHANGE, METHOD_DID_CHANGE_WATCHED_FILES, METHOD_DID_CLOSE,
        METHOD_DID_OPEN, METHOD_DID_SAVE, Uri, WorkspaceStateTopic,
    },
    task_queue::LspTaskQueueState,
    trust::{
        CachedTrust, LspDynamicGrammars, active_callback_ids, is_kiban_config_path,
        load_workspace_plan, publish_diagnostics, publish_workspace_state_changed,
        resolve_lsp_policy,
    },
    workspace::{SyntaxErrorPolicy, WarmupSnapshot, WorkspacePool, spawn_warmup},
};
use crate::cli::current_host_os;

const DUPLICATES_RULE_ID: &str = "duplicates";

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
    edge_cache: StubEdgeCache,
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
            options.debounce_ms,
            options.skip_peers_on_syntax_error,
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
            edge_cache: StubEdgeCache::default(),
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
                self.options.debounce_ms,
                self.options.skip_peers_on_syntax_error,
            );
            self.pack_source = pack_source;
            self.plan = plan.clone();
            self.ignore.rebuild(&self.plan);
            self.task_queue.rebuild(&self.plan);
            self.dynamic = dynamic;
            self.lsp_bridge.reset();
            self.rules = rules;
            self.pool = WorkspacePool::new();
            self.edge_cache = StubEdgeCache::default();
            self.pending_arch_notify = false;
            for doc in self.documents.values() {
                if self.ignore.is_nested_ignore_path(&doc.rel_path)
                    || self.ignore.is_ignored(&self.repo_root, &doc.rel_path)
                {
                    continue;
                }
                let _ = self.pool.update_buffer(
                    &self.plan,
                    self.duplicate_runner.as_ref(),
                    self.dynamic.registry(),
                    &doc.rel_path,
                    &doc.text,
                    SyntaxErrorPolicy::IncludePeers,
                );
            }
            self.warmup_rx = Some(spawn_warmup(
                self.repo_root.clone(),
                plan,
                self.dynamic.registry().clone(),
            ));
        }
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

    fn handle_save(
        &mut self,
        connection: &Connection,
        params: DidSaveTextDocumentParams,
    ) -> Result<(), KibanError> {
        let rel = rel_path_for_uri(&self.repo_root, &params.text_document.uri);
        let key = params.text_document.uri.as_str().to_owned();
        let version = self.documents.get(&key).and_then(|doc| doc.version);
        match rel.as_deref() {
            Some(path) if is_kiban_config_path(path) => {
                self.reload_plan();
                self.refresh_all_open_documents(connection)?;
                self.notify_state_changed(connection, WorkspaceStateTopic::Duplicates)?;
                self.notify_state_changed(connection, WorkspaceStateTopic::Architecture)?;
                self.notify_state_changed(connection, WorkspaceStateTopic::Trust)?;
            }
            Some(path) if self.task_queue.is_task_source_path(path) => {
                let live_text = params
                    .text
                    .or_else(|| fs::read_to_string(self.repo_root.join(path)).ok());
                self.handle_task_source_document(
                    connection,
                    params.text_document.uri,
                    path.to_owned(),
                    live_text,
                    version,
                    TaskEditTrigger::Save,
                )?;
            }
            Some(path) if self.ignore.is_nested_ignore_path(path) => {
                let live_text = params
                    .text
                    .or_else(|| fs::read_to_string(self.repo_root.join(path)).ok());
                self.handle_nested_ignore_document(
                    connection,
                    params.text_document.uri,
                    path.to_owned(),
                    live_text,
                    version,
                )?;
            }
            other => {
                self.task_queue.reset_resolver_cache();
                let next_text = params.text.or_else(|| {
                    other.and_then(|path| fs::read_to_string(self.repo_root.join(path)).ok())
                });
                if let Some(text) = next_text {
                    self.open_or_update(
                        connection,
                        params.text_document.uri,
                        text,
                        version,
                        EvalMode::Full,
                    )?;
                    self.pending_arch_notify = false;
                    self.notify_state_changed(connection, WorkspaceStateTopic::Architecture)?;
                }
            }
        }
        Ok(())
    }

    fn classify_document(&mut self, rel_path: &str) -> DocumentRole {
        match rel_path {
            path if self.task_queue.is_task_source_path(path) => DocumentRole::TaskSource,
            path if self.ignore.is_nested_ignore_path(path) => DocumentRole::NestedIgnore,
            path if self.ignore.is_ignored(&self.repo_root, path) => DocumentRole::Ignored,
            _ => DocumentRole::Active,
        }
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
        match self.classify_document(&rel_path) {
            DocumentRole::TaskSource => self.handle_task_source_document(
                connection,
                uri,
                rel_path,
                Some(text),
                version,
                TaskEditTrigger::OpenOrChange,
            ),
            DocumentRole::NestedIgnore => {
                self.handle_nested_ignore_document(connection, uri, rel_path, Some(text), version)
            }
            DocumentRole::Ignored => {
                self.pool.remove_file(&rel_path);
                let key = uri.as_str().to_owned();
                self.documents.insert(
                    key,
                    OpenDocument::static_doc(
                        uri.clone(),
                        rel_path,
                        text,
                        version,
                        Vec::new(),
                        Vec::new(),
                    ),
                );
                publish_diagnostics(connection, uri, version, Vec::new())
            }
            DocumentRole::Active => {
                self.eval_active_document(connection, uri, rel_path, text, version, mode)
            }
        }
    }

    fn eval_active_document(
        &mut self,
        connection: &Connection,
        uri: Uri,
        rel_path: String,
        text: String,
        version: Option<i32>,
        mode: EvalMode,
    ) -> Result<(), KibanError> {
        if self.sync_dynamic_trust() {
            self.notify_state_changed(connection, WorkspaceStateTopic::Trust)?;
        }
        let key = uri.as_str().to_owned();
        let mut local_diags = evaluate_in_process_buffer_with_grammars(
            &self.repo_root,
            &self.plan,
            &self.rules,
            self.dynamic.registry(),
            &rel_path,
            &text,
            &[],
        )
        .unwrap_or_default();
        let trust = self.trust_level();
        local_diags.extend(self.task_queue.audit_buffer(
            &self.repo_root,
            &self.plan,
            &self.pack_source,
            trust,
            &rel_path,
            &text,
        ));
        local_diags.extend(self.dynamic.diagnostics_for(
            &self.plan,
            &self.options.grammars,
            &rel_path,
        ));

        let skip_policy = if self.lsp_policy.skip_peers_on_syntax_error {
            SyntaxErrorPolicy::SkipPeers
        } else {
            SyntaxErrorPolicy::IncludePeers
        };
        let idx_outcome = self.pool.update_buffer(
            &self.plan,
            self.duplicate_runner.as_ref(),
            self.dynamic.registry(),
            &rel_path,
            &text,
            skip_policy,
        );
        let prev_doc = self.documents.get(&key);
        let prev_peer_diags = prev_doc.map_or_else(Vec::new, |doc| doc.peer_diagnostics.clone());
        let prev_had_syntax_error = prev_doc.is_some_and(|doc| doc.had_syntax_error);
        let has_syntax_error = idx_outcome.is_some_and(|out| out.has_syntax_error);
        let dup_changed = idx_outcome.is_some_and(|out| out.delta.dup_changed);
        let stub_changed = idx_outcome.is_some_and(|out| out.delta.stub_changed);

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
        if !skip_peer_now {
            let schedule_peers = self.duplicate_runner.is_some()
                && match mode {
                    EvalMode::Full => true,
                    EvalMode::FastOnChange => dup_changed || syntax_recovered,
                };
            let schedule_arch =
                mode == EvalMode::FastOnChange && (stub_changed || syntax_recovered);
            if schedule_arch {
                self.pending_arch_notify = true;
            }
            if schedule_peers || schedule_arch {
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
                    self.options.cfg_cache_dir.as_deref(),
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

        let mut any_changed = false;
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
                any_changed = true;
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
            any_changed = true;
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
                any_changed = true;
                publish_diagnostics(connection, uri, None, lsp_diags)?;
            }
        }
        if any_changed {
            self.notify_state_changed(connection, WorkspaceStateTopic::Duplicates)?;
        }
        Ok(())
    }

    fn run_trusted_luau_callbacks(&self, rel_path: &str) -> Vec<KibanDiagnostic> {
        let host_os = current_host_os();
        let check_ids = active_callback_ids(&self.plan, host_os);
        (!check_ids.is_empty())
            .then(|| {
                let repo_files = vec![rel_path.to_owned()];
                run_luau_checks(&LuauCheckRequest {
                    repo_root: &self.repo_root,
                    plan: &self.plan,
                    pack_source: &self.pack_source,
                    check_ids: &check_ids,
                    repo_files: &repo_files,
                    budget: Phase2Budget::default(),
                })
                .ok()
            })
            .flatten()
            .map_or_else(Vec::new, |all| {
                all.into_iter()
                    .filter(|diag| diag.path == rel_path)
                    .collect()
            })
    }
}
