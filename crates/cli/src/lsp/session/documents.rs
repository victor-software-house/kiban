//! Handlers for nested ignore, task manifest, and watched-file events in
//! [`LspSession`].

use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use kiban_core::{diagnostic::sort_diagnostics, error::KibanError};
use lsp_server::Connection;

use super::{DocumentRole, EvalMode, LspSession, OpenDocument};
use crate::lsp::{
    convert::{rel_path_for_uri, to_lsp_diagnostic},
    proto::{
        DidChangeWatchedFilesParams, DidCloseTextDocumentParams, LspDiagnostic, Uri,
        WorkspaceStateTopic,
    },
    trust::{is_kiban_config_path, publish_diagnostics},
};

/// Whether a task manifest edit came from live typing or an explicit save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TaskEditTrigger {
    OpenOrChange,
    Save,
}

impl LspSession {
    pub(super) fn handle_nested_ignore_document(
        &mut self,
        connection: &Connection,
        uri: Uri,
        rel_path: String,
        live_text: Option<String>,
        version: Option<i32>,
    ) -> Result<(), KibanError> {
        let text_for_spans = live_text.clone().unwrap_or_default();
        let (folder, mut diags) = self
            .ignore
            .on_nested_edit(&self.repo_root, &rel_path, live_text);
        let sites = self
            .ignore
            .suppression_sites_for_nested_file(&self.repo_root, &rel_path);
        let trust = self.trust_level();
        diags.extend(self.task_queue.audit_sites(
            &self.repo_root,
            &self.plan,
            &self.pack_source,
            trust,
            &sites,
        ));
        sort_diagnostics(&mut diags);
        let lsp_diags: Vec<LspDiagnostic> = diags
            .iter()
            .filter_map(|diag| to_lsp_diagnostic(&self.repo_root, &text_for_spans, diag))
            .collect();
        let key = uri.as_str().to_owned();
        self.documents.insert(
            key,
            OpenDocument::static_doc(
                uri.clone(),
                rel_path,
                text_for_spans,
                version,
                diags,
                lsp_diags.clone(),
            ),
        );
        publish_diagnostics(connection, uri, version, lsp_diags)?;
        self.refresh_subtree_documents(connection, &folder)
    }

    pub(super) fn handle_task_source_document(
        &mut self,
        connection: &Connection,
        uri: Uri,
        rel_path: String,
        live_text: Option<String>,
        version: Option<i32>,
        trigger: TaskEditTrigger,
    ) -> Result<(), KibanError> {
        let text_for_spans = live_text.clone().unwrap_or_default();
        let trust = self.trust_level();
        let outcome = self.task_queue.on_source_edit(
            &self.repo_root,
            &rel_path,
            live_text,
            &self.plan,
            &self.pack_source,
            trust,
        );
        let lsp_diags: Vec<LspDiagnostic> = outcome
            .diagnostics
            .iter()
            .filter_map(|diag| to_lsp_diagnostic(&self.repo_root, &text_for_spans, diag))
            .collect();
        let key = uri.as_str().to_owned();
        self.documents.insert(
            key,
            OpenDocument::static_doc(
                uri.clone(),
                rel_path,
                text_for_spans,
                version,
                outcome.diagnostics,
                lsp_diags.clone(),
            ),
        );
        publish_diagnostics(connection, uri, version, lsp_diags)?;
        if trigger == TaskEditTrigger::Save || outcome.index_changed {
            self.refresh_open_non_task_documents(connection)?;
        }
        Ok(())
    }

    pub(super) fn handle_close(
        &mut self,
        connection: &Connection,
        params: DidCloseTextDocumentParams,
    ) -> Result<(), KibanError> {
        let key = params.text_document.uri.as_str().to_owned();
        if let Some(closed) = self.documents.remove(&key) {
            match self.classify_document(&closed.rel_path) {
                DocumentRole::TaskSource => {
                    let trust = self.trust_level();
                    let _ = self.task_queue.on_source_edit(
                        &self.repo_root,
                        &closed.rel_path,
                        None,
                        &self.plan,
                        &self.pack_source,
                        trust,
                    );
                    publish_diagnostics(connection, params.text_document.uri, None, Vec::new())?;
                    return self.refresh_open_non_task_documents(connection);
                }
                DocumentRole::NestedIgnore => {
                    let (folder, _) =
                        self.ignore
                            .on_nested_edit(&self.repo_root, &closed.rel_path, None);
                    publish_diagnostics(connection, params.text_document.uri, None, Vec::new())?;
                    return self.refresh_subtree_documents(connection, &folder);
                }
                DocumentRole::Ignored => {
                    self.pool.remove_file(&closed.rel_path);
                }
                DocumentRole::Active => {
                    self.pool.reload_from_disk(
                        &self.repo_root,
                        &self.plan,
                        self.duplicate_runner.as_ref(),
                        self.dynamic.registry(),
                        &closed.rel_path,
                    );
                }
            }
        }
        publish_diagnostics(connection, params.text_document.uri, None, Vec::new())?;
        self.pending_arch_notify = false;
        self.notify_state_changed(connection, WorkspaceStateTopic::Architecture)?;
        if self.duplicate_runner.is_some() {
            let delay = Duration::from_millis(self.lsp_policy.debounce_ms);
            self.pending_peer_deadline = Some(Instant::now() + delay);
        }
        Ok(())
    }

    pub(super) fn handle_watched_files_changed(
        &mut self,
        connection: &Connection,
        params: DidChangeWatchedFilesParams,
    ) -> Result<(), KibanError> {
        let mut reload_plan = false;
        let mut ignore_folders = BTreeSet::new();
        let mut refresh_task_docs = false;

        for event in params.changes {
            let Some(rel_path) = rel_path_for_uri(&self.repo_root, &event.uri) else {
                continue;
            };
            if is_kiban_config_path(&rel_path) {
                reload_plan = true;
                continue;
            }
            if self.ignore.is_nested_ignore_path(&rel_path) {
                ignore_folders.insert(self.ignore.invalidate_on_disk_change(&rel_path));
            }
            if self.task_queue.is_task_source_path(&rel_path) {
                let trust = self.trust_level();
                if self.task_queue.invalidate_on_disk_change(
                    &self.repo_root,
                    &rel_path,
                    &self.plan,
                    &self.pack_source,
                    trust,
                ) {
                    refresh_task_docs = true;
                }
            }
        }

        if reload_plan {
            self.reload_plan();
            self.refresh_all_open_documents(connection)?;
            self.notify_state_changed(connection, WorkspaceStateTopic::Duplicates)?;
            self.notify_state_changed(connection, WorkspaceStateTopic::Architecture)?;
            return self.notify_state_changed(connection, WorkspaceStateTopic::Trust);
        }
        let mut refreshed_keys = BTreeSet::new();
        if refresh_task_docs {
            let targets: Vec<(String, Uri, String, Option<i32>)> = self
                .documents
                .iter()
                .filter(|(_, doc)| !self.task_queue.is_task_source_path(&doc.rel_path))
                .map(|(key, doc)| (key.clone(), doc.uri.clone(), doc.text.clone(), doc.version))
                .collect();
            for (key, uri, text, version) in targets {
                refreshed_keys.insert(key);
                self.open_or_update(connection, uri, text, version, EvalMode::Full)?;
            }
        }
        for folder in ignore_folders {
            let targets: Vec<(String, Uri, String, Option<i32>)> = self
                .documents
                .iter()
                .filter(|(key, doc)| {
                    !refreshed_keys.contains(*key)
                        && self.ignore.doc_in_subtree(&doc.rel_path, &folder)
                })
                .map(|(key, doc)| (key.clone(), doc.uri.clone(), doc.text.clone(), doc.version))
                .collect();
            for (key, uri, text, version) in targets {
                refreshed_keys.insert(key);
                self.open_or_update(connection, uri, text, version, EvalMode::Full)?;
            }
        }
        Ok(())
    }

    pub(super) fn refresh_all_open_documents(
        &mut self,
        connection: &Connection,
    ) -> Result<(), KibanError> {
        let targets: Vec<(Uri, String, Option<i32>)> = self
            .documents
            .values()
            .map(|doc| (doc.uri.clone(), doc.text.clone(), doc.version))
            .collect();
        for (uri, text, version) in targets {
            self.open_or_update(connection, uri, text, version, EvalMode::Full)?;
        }
        Ok(())
    }

    pub(super) fn refresh_open_non_task_documents(
        &mut self,
        connection: &Connection,
    ) -> Result<(), KibanError> {
        let targets: Vec<(Uri, String, Option<i32>)> = self
            .documents
            .values()
            .filter(|doc| !self.task_queue.is_task_source_path(&doc.rel_path))
            .map(|doc| (doc.uri.clone(), doc.text.clone(), doc.version))
            .collect();
        for (uri, text, version) in targets {
            self.open_or_update(connection, uri, text, version, EvalMode::Full)?;
        }
        Ok(())
    }

    pub(super) fn refresh_subtree_documents(
        &mut self,
        connection: &Connection,
        folder: &str,
    ) -> Result<(), KibanError> {
        let targets: Vec<(Uri, String, Option<i32>)> = self
            .documents
            .values()
            .filter(|doc| self.ignore.doc_in_subtree(&doc.rel_path, folder))
            .map(|doc| (doc.uri.clone(), doc.text.clone(), doc.version))
            .collect();
        for (uri, text, version) in targets {
            self.open_or_update(connection, uri, text, version, EvalMode::Full)?;
        }
        Ok(())
    }
}
