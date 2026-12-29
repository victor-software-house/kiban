//! Small typed Language Server Protocol (LSP) 3.17 structs for `kiban lsp`.
//!
//! Dropping `lsp-types` avoids compiling serde code for over one hundred unused
//! types.
//! Wire JSON matches LSP 3.17 and ignores extra client fields.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// LSP method for document open notifications.
pub(super) const METHOD_DID_OPEN: &str = "textDocument/didOpen";
/// LSP method for document change notifications.
pub(super) const METHOD_DID_CHANGE: &str = "textDocument/didChange";
/// LSP method for document save notifications.
pub(super) const METHOD_DID_SAVE: &str = "textDocument/didSave";
/// LSP method for document close notifications.
pub(super) const METHOD_DID_CLOSE: &str = "textDocument/didClose";
/// LSP method for watched file change notifications.
pub(super) const METHOD_DID_CHANGE_WATCHED_FILES: &str = "workspace/didChangeWatchedFiles";
/// LSP method for server diagnostic notifications.
pub(super) const METHOD_PUBLISH_DIAGNOSTICS: &str = "textDocument/publishDiagnostics";
/// LSP method for quick-fix code action requests.
pub(super) const METHOD_CODE_ACTION: &str = "textDocument/codeAction";
/// LSP method for lazy two-phase code action resolution.
pub(super) const METHOD_CODE_ACTION_RESOLVE: &str = "codeAction/resolve";
/// LSP method for full-document formatting requests.
pub(super) const METHOD_FORMATTING: &str = "textDocument/formatting";
/// Custom LSP request returning workspace duplicate clusters.
pub(super) const METHOD_WORKSPACE_DUPLICATES: &str = "kiban/workspaceDuplicates";
/// Custom LSP request returning side-by-side compare data for one cluster.
pub(super) const METHOD_CLUSTER_COMPARE: &str = "kiban/clusterCompare";
/// Custom LSP request returning architecture audit, dependency matrix, and
/// hotspots.
pub(super) const METHOD_ARCHITECTURE_OVERVIEW: &str = "kiban/architectureOverview";
/// Custom LSP request returning workspace trust and pending callback status.
pub(super) const METHOD_TRUST_STATUS: &str = "kiban/trustStatus";
/// Custom LSP notification sent when workspace views should refresh.
pub(super) const METHOD_WORKSPACE_STATE_CHANGED: &str = "kiban/workspaceStateChanged";

/// LSP `TextDocumentSyncKind.Full` (`1`).
pub(super) const SYNC_KIND_FULL: u8 = 1;
/// LSP `DiagnosticSeverity.Error` (`1`).
pub(super) const SEVERITY_ERROR: u8 = 1;
/// LSP `DiagnosticSeverity.Warning` (`2`).
pub(super) const SEVERITY_WARNING: u8 = 2;
/// LSP `CodeActionKind.QuickFix` (`"quickfix"`).
pub(super) const CODE_ACTION_KIND_QUICKFIX: &str = "quickfix";
/// LSP `CodeActionKind.RefactorExtract` (`"refactor.extract"`).
pub(super) const CODE_ACTION_KIND_REFACTOR_EXTRACT: &str = "refactor.extract";
/// LSP `CodeActionKind.SourceOrganizeImports` (`"source.organizeImports"`).
pub(super) const CODE_ACTION_KIND_ORGANIZE_IMPORTS: &str = "source.organizeImports";

/// Document URI string (`file://...`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct Uri(String);

impl Uri {
    #[must_use]
    pub(super) const fn from_string(raw: String) -> Self {
        Self(raw)
    }

    #[must_use]
    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

/// Client `workspace.workspaceEdit` capability subset from `initialize`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkspaceEditClientCapabilities {
    #[serde(default)]
    pub(super) document_changes: Option<bool>,
    #[serde(default)]
    pub(super) resource_operations: Option<Vec<String>>,
}

/// Client `workspace` capability subset from `initialize`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkspaceClientCapabilities {
    #[serde(default)]
    pub(super) workspace_edit: Option<WorkspaceEditClientCapabilities>,
}

/// Client capabilities subset read from `InitializeParams`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ClientCapabilities {
    #[serde(default)]
    pub(super) workspace: Option<WorkspaceClientCapabilities>,
}

/// Whether the LSP client can apply `CreateFile` entries in `WorkspaceEdit`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClientFileCreateSupport {
    /// Client allows file creation or omitted `workspaceEdit` capabilities.
    #[default]
    Supported,
    /// Client disabled `documentChanges` or omitted `"create"` in
    /// `resourceOperations`.
    Unsupported,
}

/// Subset of LSP 3.17 `InitializeParams` read by `kiban lsp`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct InitializeParams {
    #[serde(default)]
    pub(super) workspace_folders: Option<Vec<WorkspaceFolder>>,
    #[serde(default)]
    pub(super) root_uri: Option<Uri>,
    #[serde(default)]
    pub(super) capabilities: ClientCapabilities,
}

impl InitializeParams {
    /// Checks whether the client can create new files in a `WorkspaceEdit`.
    #[must_use]
    pub(super) fn file_create_support(&self) -> ClientFileCreateSupport {
        let supported = self
            .capabilities
            .workspace
            .as_ref()
            .and_then(|ws| ws.workspace_edit.as_ref())
            .is_none_or(|ws_edit| {
                ws_edit.document_changes != Some(false)
                    && ws_edit
                        .resource_operations
                        .as_ref()
                        .is_none_or(|ops| ops.iter().any(|op| op == "create"))
            });
        if supported {
            ClientFileCreateSupport::Supported
        } else {
            ClientFileCreateSupport::Unsupported
        }
    }
}

/// One workspace folder entry in `InitializeParams`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkspaceFolder {
    pub(super) uri: Uri,
}

/// LSP 3.17 `CodeActionOptions` advertising supported categories and lazy
/// `codeAction/resolve`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CodeActionOptions {
    #[serde(rename = "codeActionKinds")]
    pub(super) supported_categories: Vec<String>,
    pub(super) resolve_provider: bool,
}

/// Subset of LSP 3.17 `ServerCapabilities` advertised by `kiban lsp`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ServerCapabilities {
    pub(super) text_document_sync: TextDocumentSyncOptions,
    pub(super) code_action_provider: CodeActionOptions,
    pub(super) document_formatting_provider: bool,
}

/// LSP 3.17 `TextDocumentSyncOptions`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TextDocumentSyncOptions {
    pub(super) open_close: bool,
    pub(super) change: u8,
    pub(super) save: SaveOptions,
}

/// LSP 3.17 `SaveOptions`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SaveOptions {
    pub(super) include_text: bool,
}

/// Zero-based UTF-16 document position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Position {
    pub(super) line: u32,
    pub(super) character: u32,
}

/// Half-open UTF-16 document range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Range {
    pub(super) start: Position,
    pub(super) end: Position,
}

/// LSP 3.17 `Location`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Location {
    pub(super) uri: Uri,
    pub(super) range: Range,
}

/// LSP 3.17 `DiagnosticRelatedInformation`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DiagnosticRelatedInformation {
    pub(super) location: Location,
    pub(super) message: String,
}

/// LSP 3.17 `Diagnostic`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LspDiagnostic {
    pub(super) range: Range,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) severity: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) source: Option<String>,
    pub(super) message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) related_information: Option<Vec<DiagnosticRelatedInformation>>,
}

/// LSP 3.17 `TextEdit` (or `AnnotatedTextEdit` when `annotation_id` is set).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LspTextEdit {
    pub(super) range: Range,
    pub(super) new_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) annotation_id: Option<String>,
}

/// LSP 3.17 `OptionalVersionedTextDocumentIdentifier`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OptionalVersionedTextDocumentIdentifier {
    pub(super) uri: Uri,
    pub(super) version: Option<i32>,
}

/// One entry in an LSP 3.17 `WorkspaceEdit.documentChanges` list
/// (`CreateFile` or `TextDocumentEdit`), kept flat to avoid serde buffering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DocumentChange {
    #[serde(rename = "kind", default, skip_serializing_if = "Option::is_none")]
    pub(super) resource_op: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) uri: Option<Uri>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) text_document: Option<OptionalVersionedTextDocumentIdentifier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) edits: Option<Vec<LspTextEdit>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) annotation_id: Option<String>,
}

impl DocumentChange {
    pub(super) fn create_file_annotated(uri: Uri, annotation_id: &str) -> Self {
        Self {
            resource_op: Some("create".to_owned()),
            uri: Some(uri),
            text_document: None,
            edits: None,
            annotation_id: Some(annotation_id.to_owned()),
        }
    }

    pub(super) fn text_document_edit(uri: Uri, edits: Vec<LspTextEdit>) -> Self {
        Self {
            resource_op: None,
            uri: None,
            text_document: Some(OptionalVersionedTextDocumentIdentifier { uri, version: None }),
            edits: Some(edits),
            annotation_id: None,
        }
    }
}

/// LSP 3.17 `ChangeAnnotation` guiding editor Refactor Preview confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ChangeAnnotation {
    pub(super) label: String,
    pub(super) needs_confirmation: bool,
}

/// LSP 3.17 `WorkspaceEdit` with deterministic URI key ordering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkspaceEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) changes: Option<BTreeMap<Uri, Vec<LspTextEdit>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) document_changes: Option<Vec<DocumentChange>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) change_annotations: Option<BTreeMap<String, ChangeAnnotation>>,
}

/// Opaque token stored on lazy [`CodeAction`] stubs for `codeAction/resolve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CodeActionResolveToken {
    pub(super) uri: Uri,
    pub(super) expected_content_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) diagnostic_index: Option<usize>,
    #[serde(
        rename = "actionKind",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) action_category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) extract_rel_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) extract_symbols: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) extract_target_path: Option<String>,
}

/// LSP 3.17 `CodeAction`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CodeAction {
    pub(super) title: String,
    #[serde(rename = "kind", skip_serializing_if = "Option::is_none")]
    pub(super) action_category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) diagnostics: Option<Vec<LspDiagnostic>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) is_preferred: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) edit: Option<WorkspaceEdit>,
    #[serde(rename = "data", skip_serializing_if = "Option::is_none")]
    pub(super) resolve_token: Option<CodeActionResolveToken>,
}

/// LSP 3.17 `TextDocumentIdentifier`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TextDocumentIdentifier {
    pub(super) uri: Uri,
}

/// LSP 3.17 `VersionedTextDocumentIdentifier`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VersionedTextDocumentIdentifier {
    pub(super) uri: Uri,
    pub(super) version: i32,
}

/// LSP 3.17 `TextDocumentItem`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OpenTextDocument {
    pub(super) uri: Uri,
    pub(super) version: i32,
    pub(super) text: String,
}

/// LSP 3.17 `TextDocumentContentChangeEvent`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TextDocumentContentChangeEvent {
    pub(super) text: String,
}

/// LSP 3.17 `DidOpenTextDocumentParams`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DidOpenTextDocumentParams {
    pub(super) text_document: OpenTextDocument,
}

/// LSP 3.17 `DidChangeTextDocumentParams`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DidChangeTextDocumentParams {
    pub(super) text_document: VersionedTextDocumentIdentifier,
    pub(super) content_changes: Vec<TextDocumentContentChangeEvent>,
}

/// LSP 3.17 `DidSaveTextDocumentParams`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DidSaveTextDocumentParams {
    pub(super) text_document: TextDocumentIdentifier,
    #[serde(default)]
    pub(super) text: Option<String>,
}

/// LSP 3.17 `DidCloseTextDocumentParams`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DidCloseTextDocumentParams {
    pub(super) text_document: TextDocumentIdentifier,
}

/// One file event in `workspace/didChangeWatchedFiles`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FileEvent {
    pub(super) uri: Uri,
}

/// LSP 3.17 `DidChangeWatchedFilesParams`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DidChangeWatchedFilesParams {
    pub(super) changes: Vec<FileEvent>,
}

/// LSP 3.17 `PublishDiagnosticsParams`.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct PublishDiagnosticsParams {
    pub(super) uri: Uri,
    pub(super) diagnostics: Vec<LspDiagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) version: Option<i32>,
}

/// LSP 3.17 `CodeActionContext` subset read by `kiban lsp`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CodeActionContext {
    #[serde(default)]
    pub(super) only: Option<Vec<String>>,
}

/// LSP 3.17 `CodeActionParams`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CodeActionParams {
    pub(super) text_document: TextDocumentIdentifier,
    pub(super) range: Range,
    #[serde(default)]
    pub(super) context: CodeActionContext,
}

/// LSP 3.17 `DocumentFormattingParams`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DocumentFormattingParams {
    pub(super) text_document: TextDocumentIdentifier,
}

/// Workspace view slice that changed inside `kiban lsp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum WorkspaceStateTopic {
    Duplicates,
    Architecture,
    Trust,
}

/// Payload for `kiban/workspaceStateChanged` notifications.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkspaceStateChangedParams {
    #[serde(rename = "kind")]
    pub(super) topic: WorkspaceStateTopic,
    pub(super) revision: u64,
}
