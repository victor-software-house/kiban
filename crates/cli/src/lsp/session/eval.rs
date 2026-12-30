//! Document save, evaluation, external adapter/LSP bridge, and peer refresh
//! handlers for [`LspSession`].

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    time::{Duration, Instant},
};

use kiban_core::{
    diagnostic::{Diagnostic as KibanDiagnostic, sort_diagnostics},
    error::KibanError,
    trust::TrustLevel,
};
use kiban_engine::{
    adapters::run_adapters_on_buffer, buffer::evaluate_in_process_buffer_with_grammars,
};
use lsp_server::Connection;

use super::{DocumentRole, EvalMode, LspSession, OpenDocument, documents::TaskEditTrigger};
use crate::lsp::{
    bridge::ExternalBridgePolicy,
    convert::{path_to_uri, rel_path_for_uri, to_lsp_diagnostic},
    proto::{DidSaveTextDocumentParams, LspDiagnostic, Uri, WorkspaceStateTopic},
    trust::{is_kiban_config_path, publish_diagnostics},
    workspace::{MarkdownVisibility, SyntaxErrorPolicy},
};

const DUPLICATES_RULE_ID: &str = "duplicates";

impl LspSession {
    pub(super) fn handle_save(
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

    pub(super) fn classify_document(&mut self, rel_path: &str) -> DocumentRole {
        match rel_path {
            path if self.task_queue.is_task_source_path(path) => DocumentRole::TaskSource,
            path if self.ignore.is_nested_ignore_path(path) => DocumentRole::NestedIgnore,
            path if self.ignore.is_ignored(&self.repo_root, path) => DocumentRole::Ignored,
            _ => DocumentRole::Active,
        }
    }

    pub(super) fn open_or_update(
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
                self.pool.sync_markdown_path(
                    &self.repo_root,
                    &rel_path,
                    MarkdownVisibility::Ignored,
                );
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
                self.pool.sync_markdown_path(
                    &self.repo_root,
                    &rel_path,
                    MarkdownVisibility::Active,
                );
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
            let schedule_arch = stub_changed || syntax_recovered;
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
                let bridge_policy = if self.options.flags.no_lsp {
                    ExternalBridgePolicy::Disabled
                } else {
                    ExternalBridgePolicy::Enabled
                };
                ext.extend(self.lsp_bridge.pull_diagnostics(
                    &self.repo_root,
                    &self.plan,
                    trust,
                    bridge_policy,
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

    pub(super) fn refresh_cross_file_peers(
        &mut self,
        connection: &Connection,
    ) -> Result<(), KibanError> {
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
}
