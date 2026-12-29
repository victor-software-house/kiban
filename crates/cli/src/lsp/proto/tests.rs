use std::collections::BTreeMap;

use serde_json::json;

use super::{
    CODE_ACTION_KIND_QUICKFIX, CodeAction, CodeActionOptions, CodeActionParams, InitializeParams,
    LspDiagnostic, LspTextEdit, Position, PublishDiagnosticsParams, Range, SEVERITY_ERROR,
    SYNC_KIND_FULL, SaveOptions, ServerCapabilities, TextDocumentSyncOptions, Uri, WorkspaceEdit,
};

#[test]
fn initialize_params_accepts_unknown_editor_fields() {
    let payload = json!({
        "processId": 4242,
        "clientInfo": { "name": "editor", "version": "1.0" },
        "capabilities": { "workspace": { "workspaceFolders": true } },
        "trace": "verbose",
        "workspaceFolders": [{ "uri": "file:///tmp/repo", "name": "repo", "extra": 1 }]
    });
    let parsed: InitializeParams =
        serde_json::from_value(payload).expect("initialize params with extra fields must parse");
    let folders = parsed
        .workspace_folders
        .expect("workspaceFolders must exist");
    assert_eq!(folders.len(), 1, "expected one folder");
    assert_eq!(
        folders.first().map(|folder| folder.uri.as_str()),
        Some("file:///tmp/repo"),
        "folder URI must match"
    );
}

#[test]
fn server_capabilities_match_lsp_317_json_schema() {
    let caps = ServerCapabilities {
        text_document_sync: TextDocumentSyncOptions {
            open_close: true,
            change: SYNC_KIND_FULL,
            save: SaveOptions { include_text: true },
        },
        code_action_provider: CodeActionOptions {
            supported_categories: vec!["quickfix".to_owned(), "source.organizeImports".to_owned()],
            resolve_provider: true,
        },
        document_formatting_provider: true,
    };
    let encoded = serde_json::to_value(caps).expect("encode capabilities");
    assert_eq!(
        encoded,
        json!({
            "textDocumentSync": {
                "openClose": true,
                "change": 1,
                "save": { "includeText": true }
            },
            "codeActionProvider": {
                "codeActionKinds": ["quickfix", "source.organizeImports"],
                "resolveProvider": true
            },
            "documentFormattingProvider": true
        }),
        "server capabilities JSON must match LSP 3.17"
    );
}

#[test]
fn diagnostics_and_code_actions_round_trip_cleanly() {
    let uri = Uri("file:///tmp/repo/src/lib.rs".to_owned());
    let range = Range {
        start: Position {
            line: 2,
            character: 4,
        },
        end: Position {
            line: 2,
            character: 12,
        },
    };
    let diag = LspDiagnostic {
        range,
        severity: Some(SEVERITY_ERROR),
        code: Some("rust/no-escaped-quote".to_owned()),
        source: Some("kiban".to_owned()),
        message: "use raw string".to_owned(),
        related_information: None,
    };
    let pub_params = PublishDiagnosticsParams {
        uri: uri.clone(),
        diagnostics: vec![diag.clone()],
        version: Some(3),
    };
    let encoded_pub = serde_json::to_value(&pub_params).expect("encode publishDiagnostics");
    assert_eq!(
        encoded_pub["diagnostics"][0]["severity"],
        json!(1),
        "error severity must serialize as 1"
    );
    let decoded_pub: PublishDiagnosticsParams =
        serde_json::from_value(encoded_pub).expect("decode publishDiagnostics");
    assert_eq!(
        decoded_pub, pub_params,
        "publishDiagnostics must round-trip"
    );

    let mut changes = BTreeMap::new();
    changes.insert(
        uri.clone(),
        vec![LspTextEdit {
            range,
            new_text: r##"r#"ok"#"##.to_owned(),
            annotation_id: None,
        }],
    );
    let action = CodeAction {
        title: "Fix [rust/no-escaped-quote]: use raw string".to_owned(),
        action_category: Some(CODE_ACTION_KIND_QUICKFIX.to_owned()),
        diagnostics: Some(vec![diag]),
        is_preferred: Some(true),
        edit: Some(WorkspaceEdit {
            changes: Some(changes),
            document_changes: None,
            change_annotations: None,
        }),
        resolve_token: None,
    };
    let encoded_action = serde_json::to_value(&action).expect("encode code action");
    assert_eq!(
        encoded_action["kind"],
        json!("quickfix"),
        "CodeAction kind must serialize as quickfix"
    );
    assert_eq!(
        encoded_action["edit"]["changes"]["file:///tmp/repo/src/lib.rs"][0]["newText"],
        json!(r##"r#"ok"#"##),
        "WorkspaceEdit changes must serialize camelCase newText"
    );
    let req = json!({
        "textDocument": { "uri": uri.as_str() },
        "range": range,
        "context": { "diagnostics": [], "only": ["quickfix"] }
    });
    let parsed_req: CodeActionParams =
        serde_json::from_value(req).expect("CodeActionParams with extra context must parse");
    assert_eq!(
        parsed_req.text_document.uri, uri,
        "CodeActionParams URI must match"
    );
}
