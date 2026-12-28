//! Handlers for nested ignore and task files in [`LspSession`].

use kiban_core::{diagnostic::sort_diagnostics, error::KibanError};
use lsp_server::Connection;

use super::{EvalMode, LspSession, OpenDocument};
use crate::lsp::{
    convert::to_lsp_diagnostic,
    proto::{LspDiagnostic, Uri},
    trust::publish_diagnostics,
};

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
    ) -> Result<(), KibanError> {
        let text_for_spans = live_text.clone().unwrap_or_default();
        let trust = self.trust_level();
        let diags = self.task_queue.on_source_edit(
            &self.repo_root,
            &rel_path,
            live_text,
            &self.plan,
            &self.pack_source,
            trust,
        );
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
        self.refresh_open_non_task_documents(connection)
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
