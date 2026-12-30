//! Blocking JSON-RPC 2.0 language server bridge (`kiban-lsp-client`).
//!
//! Connects to warm local sockets (`unix://` or loopback `tcp://127.0.0.1`) or
//! lazily spawns installed language servers for candidate-only semantic
//! enrichment. Never downloads external binaries and uses zero async runtimes.

pub mod config;
pub mod encoding;
pub mod queries;
pub mod registry;
mod spawn;
pub mod transport;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::{Path, PathBuf},
};

use kiban_core::{diagnostic::Diagnostic, trust::TrustLevel};
use serde::{Deserialize, Serialize};

use self::transport::{LspConnection, path_to_file_uri};
pub use self::{
    config::{
        BinarySpec, CliLspOverride, DEFAULT_PROBE_TIMEOUT_MS, DEFAULT_REQUEST_TIMEOUT_MS,
        DEFAULT_STARTUP_TIMEOUT_MS, ExecutionSurface, FeatureMask, FeatureMaskOverlay,
        LspBridgeConfig, ServerOverlay, ServerSpec, SurfaceMode,
    },
    encoding::{OffsetEncoding, byte_offset_to_position, position_to_byte_offset},
    queries::{
        CallDirection, CallHierarchyHit, HoverSignature, InlayTypeHint, LocationHit,
        PreparedRename, SemanticTokenHit, WorkspaceTextEdit,
    },
    registry::{
        BinaryOrigin, ResolvedBinary, builtin_servers, default_server_ids_for_language,
        discover_server_binary, discover_server_binary_with_trust, probe_binary,
        resolve_language_server_ids, resolve_servers_for_language,
    },
};

/// One diagnostic note recorded when Layer-2 enrichment degrades or times out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeEvidenceNote {
    /// Target language key.
    pub language: String,
    /// Server ID when known.
    pub server_id: Option<String>,
    /// Short explanation of why Layer-1 fallback was kept.
    pub reason: String,
}

/// Active connection bundle paired with its resolved feature mask.
struct LiveClient {
    conn: LspConnection,
    features: FeatureMask,
    opened_uris: BTreeSet<String>,
}

/// Session-scoped bridge managing warm socket attaches and lazy stdio servers.
pub struct LspBridge {
    repo_root: PathBuf,
    config: LspBridgeConfig,
    surface: ExecutionSurface,
    cli_override: CliLspOverride,
    trust_level: TrustLevel,
    clients: BTreeMap<String, Option<LiveClient>>,
    evidence: Vec<BridgeEvidenceNote>,
}

impl fmt::Debug for LspBridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LspBridge")
            .field("repo_root", &self.repo_root)
            .field("surface", &self.surface)
            .field("cli_override", &self.cli_override)
            .field("trust_level", &self.trust_level)
            .field("active_languages", &self.clients.keys().collect::<Vec<_>>())
            .field("evidence_count", &self.evidence.len())
            .finish_non_exhaustive()
    }
}

impl LspBridge {
    /// Creates a lazy bridge that connects only on the first candidate query.
    #[must_use]
    pub fn new(
        repo_root: PathBuf,
        config: LspBridgeConfig,
        surface: ExecutionSurface,
        cli_override: CliLspOverride,
        trust_level: TrustLevel,
    ) -> Self {
        Self {
            repo_root,
            config,
            surface,
            cli_override,
            trust_level,
            clients: BTreeMap::new(),
            evidence: Vec::new(),
        }
    }

    /// Returns the effective mode for this bridge instance.
    #[must_use]
    pub const fn mode(&self) -> SurfaceMode {
        self.config.effective_mode(self.surface, self.cli_override)
    }

    /// Returns recorded fallback or timeout notes for the evidence report.
    #[must_use]
    pub fn evidence_notes(&self) -> &[BridgeEvidenceNote] {
        &self.evidence
    }

    /// Queries `textDocument/hover` on one candidate span if a server with
    /// `features.types` is active.
    pub fn hover_signature(
        &mut self,
        lang: &str,
        rel_path: &str,
        source: &str,
        byte_offset: usize,
    ) -> Option<HoverSignature> {
        let uri = path_to_file_uri(&self.repo_root.join(rel_path));
        let client = self.ensure_client(lang)?;
        if !client.features.type_queries {
            return None;
        }
        ensure_open(client, &uri, lang, source);
        let (line, col) =
            byte_offset_to_position(source, byte_offset, client.conn.offset_encoding());
        match queries::query_hover(&mut client.conn, &uri, line, col) {
            Ok(hit) => hit,
            Err(err) => {
                let server_id = Some(client.conn.server_id().to_owned());
                self.evidence.push(BridgeEvidenceNote {
                    language: lang.to_owned(),
                    server_id,
                    reason: format!("hover degraded to Layer 1: {err}"),
                });
                None
            }
        }
    }

    /// Queries `textDocument/inlayHint` across a line span if `features.types`
    /// is enabled.
    pub fn inlay_hints(
        &mut self,
        lang: &str,
        rel_path: &str,
        source: &str,
        start_line: u32,
        end_line: u32,
    ) -> Vec<InlayTypeHint> {
        let uri = path_to_file_uri(&self.repo_root.join(rel_path));
        let Some(client) = self
            .ensure_client(lang)
            .filter(|client| client.features.type_queries)
        else {
            return Vec::new();
        };
        ensure_open(client, &uri, lang, source);
        match queries::query_inlay_hints(&mut client.conn, &uri, start_line, end_line) {
            Ok(hints) => hints,
            Err(err) => {
                let server_id = Some(client.conn.server_id().to_owned());
                self.evidence.push(BridgeEvidenceNote {
                    language: lang.to_owned(),
                    server_id,
                    reason: format!("inlayHint degraded to Layer 1: {err}"),
                });
                Vec::new()
            }
        }
    }

    /// Queries `textDocument/semanticTokens/full` for one candidate file.
    pub fn semantic_tokens(
        &mut self,
        lang: &str,
        rel_path: &str,
        source: &str,
    ) -> Vec<SemanticTokenHit> {
        let uri = path_to_file_uri(&self.repo_root.join(rel_path));
        let Some(client) = self
            .ensure_client(lang)
            .filter(|client| client.features.semantic_tokens)
        else {
            return Vec::new();
        };
        ensure_open(client, &uri, lang, source);
        match queries::query_semantic_tokens(&mut client.conn, &uri) {
            Ok(tokens) => tokens,
            Err(err) => {
                let server_id = Some(client.conn.server_id().to_owned());
                self.evidence.push(BridgeEvidenceNote {
                    language: lang.to_owned(),
                    server_id,
                    reason: format!("semanticTokens degraded to Layer 1: {err}"),
                });
                Vec::new()
            }
        }
    }

    /// Queries `textDocument/definition` at a byte offset.
    pub fn definitions(
        &mut self,
        lang: &str,
        rel_path: &str,
        source: &str,
        byte_offset: usize,
    ) -> Vec<LocationHit> {
        let uri = path_to_file_uri(&self.repo_root.join(rel_path));
        let repo_root = self.repo_root.clone();
        let Some(client) = self
            .ensure_client(lang)
            .filter(|client| client.features.type_queries)
        else {
            return Vec::new();
        };
        ensure_open(client, &uri, lang, source);
        let (line, col) =
            byte_offset_to_position(source, byte_offset, client.conn.offset_encoding());
        match queries::query_definition(&mut client.conn, &uri, line, col, &repo_root) {
            Ok(hits) => hits,
            Err(err) => {
                let server_id = Some(client.conn.server_id().to_owned());
                self.evidence.push(BridgeEvidenceNote {
                    language: lang.to_owned(),
                    server_id,
                    reason: format!("definition degraded to Layer 1: {err}"),
                });
                Vec::new()
            }
        }
    }

    /// Queries `textDocument/references` on a candidate symbol declaration.
    ///
    /// Returns `Some(hits)` when the server answered cleanly, or `None` when
    /// unavailable or timed out (so callers keep Layer-1 confidence scores).
    pub fn references(
        &mut self,
        lang: &str,
        rel_path: &str,
        source: &str,
        byte_offset: usize,
    ) -> Option<Vec<LocationHit>> {
        let uri = path_to_file_uri(&self.repo_root.join(rel_path));
        let repo_root = self.repo_root.clone();
        let client = self.ensure_client(lang)?;
        if !client.features.references {
            return None;
        }
        ensure_open(client, &uri, lang, source);
        let (line, col) =
            byte_offset_to_position(source, byte_offset, client.conn.offset_encoding());
        match queries::query_references(&mut client.conn, &uri, line, col, &repo_root) {
            Ok(hits) => Some(hits),
            Err(err) => {
                let server_id = Some(client.conn.server_id().to_owned());
                self.evidence.push(BridgeEvidenceNote {
                    language: lang.to_owned(),
                    server_id,
                    reason: format!("references degraded to Layer 1: {err}"),
                });
                None
            }
        }
    }

    /// Queries incoming or outgoing call hierarchy entries for a symbol.
    pub fn call_hierarchy(
        &mut self,
        lang: &str,
        rel_path: &str,
        source: &str,
        byte_offset: usize,
        direction: CallDirection,
    ) -> Option<Vec<CallHierarchyHit>> {
        let uri = path_to_file_uri(&self.repo_root.join(rel_path));
        let repo_root = self.repo_root.clone();
        let client = self.ensure_client(lang)?;
        if !client.features.call_hierarchy {
            return None;
        }
        ensure_open(client, &uri, lang, source);
        let (line, col) =
            byte_offset_to_position(source, byte_offset, client.conn.offset_encoding());
        match queries::query_call_hierarchy(
            &mut client.conn,
            &uri,
            line,
            col,
            direction,
            &repo_root,
        ) {
            Ok(hits) => Some(hits),
            Err(err) => {
                let server_id = Some(client.conn.server_id().to_owned());
                self.evidence.push(BridgeEvidenceNote {
                    language: lang.to_owned(),
                    server_id,
                    reason: format!("callHierarchy degraded to Layer 1: {err}"),
                });
                None
            }
        }
    }

    /// Queries `textDocument/prepareRename` at a byte offset.
    pub fn prepare_rename(
        &mut self,
        lang: &str,
        rel_path: &str,
        source: &str,
        byte_offset: usize,
    ) -> Option<PreparedRename> {
        let uri = path_to_file_uri(&self.repo_root.join(rel_path));
        let client = self.ensure_client(lang)?;
        if !client.features.references {
            return None;
        }
        ensure_open(client, &uri, lang, source);
        let (line, col) =
            byte_offset_to_position(source, byte_offset, client.conn.offset_encoding());
        match queries::query_prepare_rename(&mut client.conn, &uri, line, col) {
            Ok(hit) => hit,
            Err(err) => {
                let server_id = Some(client.conn.server_id().to_owned());
                self.evidence.push(BridgeEvidenceNote {
                    language: lang.to_owned(),
                    server_id,
                    reason: format!("prepareRename degraded to Layer 1: {err}"),
                });
                None
            }
        }
    }

    /// Queries `textDocument/rename` at a byte offset and returns the
    /// negotiated [`OffsetEncoding`] alongside decoded workspace edits.
    pub fn rename_symbol(
        &mut self,
        lang: &str,
        rel_path: &str,
        source: &str,
        byte_offset: usize,
        new_name: &str,
    ) -> Option<(OffsetEncoding, Vec<WorkspaceTextEdit>)> {
        let uri = path_to_file_uri(&self.repo_root.join(rel_path));
        let repo_root = self.repo_root.clone();
        let client = self.ensure_client(lang)?;
        if !client.features.references {
            return None;
        }
        ensure_open(client, &uri, lang, source);
        let encoding = client.conn.offset_encoding();
        let (line, col) = byte_offset_to_position(source, byte_offset, encoding);
        match queries::query_rename(&mut client.conn, &uri, line, col, new_name, &repo_root) {
            Ok(edits) => Some((encoding, edits)),
            Err(err) => {
                let server_id = Some(client.conn.server_id().to_owned());
                self.evidence.push(BridgeEvidenceNote {
                    language: lang.to_owned(),
                    server_id,
                    reason: format!("rename degraded to Layer 1: {err}"),
                });
                None
            }
        }
    }

    /// Pulls `textDocument/diagnostic` findings for one file when enabled.
    pub fn pull_diagnostics(
        &mut self,
        lang: &str,
        rel_path: &str,
        source: &str,
    ) -> Vec<Diagnostic> {
        let uri = path_to_file_uri(&self.repo_root.join(rel_path));
        let Some(client) = self
            .ensure_client(lang)
            .filter(|client| client.features.diagnostics)
        else {
            return Vec::new();
        };
        ensure_open(client, &uri, lang, source);
        match queries::query_pull_diagnostics(&mut client.conn, &uri, rel_path, source) {
            Ok(diags) => diags,
            Err(err) => {
                let server_id = Some(client.conn.server_id().to_owned());
                self.evidence.push(BridgeEvidenceNote {
                    language: lang.to_owned(),
                    server_id,
                    reason: format!("diagnostic pull degraded to Layer 1: {err}"),
                });
                Vec::new()
            }
        }
    }

    /// Returns whether a language already has an active Layer-2 connection.
    #[must_use]
    pub fn is_connected(&self, lang: &str) -> bool {
        self.clients
            .get(&lang.to_ascii_lowercase())
            .is_some_and(Option::is_some)
    }

    fn ensure_client(&mut self, lang: &str) -> Option<&mut LiveClient> {
        let key = lang.to_ascii_lowercase();
        let mode = self.mode();
        if mode == SurfaceMode::Off {
            return None;
        }
        if !self.clients.contains_key(&key) {
            let connected = self.connect_first_available(&key, mode);
            self.clients.insert(key.clone(), connected);
        }
        self.clients.get_mut(&key).and_then(Option::as_mut)
    }

    fn connect_first_available(&mut self, lang: &str, mode: SurfaceMode) -> Option<LiveClient> {
        if !LspBridgeConfig::can_spawn_stdio(self.surface, self.trust_level) {
            self.evidence.push(BridgeEvidenceNote {
                language: lang.to_owned(),
                server_id: None,
                reason: "untrusted kiban lsp workspace blocked external server connection"
                    .to_owned(),
            });
            return None;
        }

        let allow_repo_local = LspBridgeConfig::can_use_repo_local_overrides(self.trust_level);
        let candidates = resolve_servers_for_language(lang, &self.config, &self.repo_root);
        for mut spec in candidates {
            if !allow_repo_local {
                spec.allow_remote_tcp = false;
                spec.env.0.clear();
            }
            // Warm socket takes precedence and works in both `SocketOnly` and
            // `Auto`.
            if let Some(socket_uri) = &spec.socket {
                match LspConnection::connect_socket(&spec, socket_uri, &self.repo_root) {
                    Ok(conn) => {
                        return Some(LiveClient {
                            conn,
                            features: spec.features,
                            opened_uris: BTreeSet::new(),
                        });
                    }
                    Err(err) => {
                        self.evidence.push(BridgeEvidenceNote {
                            language: lang.to_owned(),
                            server_id: Some(spec.id.clone()),
                            reason: format!("warm socket unavailable: {err}"),
                        });
                    }
                }
            }

            if mode == SurfaceMode::SocketOnly {
                continue;
            }

            let Some(resolved) =
                discover_server_binary_with_trust(&spec, &self.repo_root, self.trust_level)
            else {
                continue;
            };
            match LspConnection::spawn_stdio(&spec, &resolved.path, &self.repo_root) {
                Ok(conn) => {
                    return Some(LiveClient {
                        conn,
                        features: spec.features,
                        opened_uris: BTreeSet::new(),
                    });
                }
                Err(err) => {
                    self.evidence.push(BridgeEvidenceNote {
                        language: lang.to_owned(),
                        server_id: Some(spec.id),
                        reason: format!("stdio startup degraded to Layer 1: {err}"),
                    });
                }
            }
        }
        None
    }
}

fn ensure_open(client: &mut LiveClient, uri: &str, lang: &str, source: &str) {
    if client.opened_uris.insert(uri.to_owned()) {
        let _ = queries::send_did_open(&mut client.conn, uri, lang, source);
    }
}

/// Checks if any configured root marker exists under `repo_root`.
#[must_use]
pub fn has_root_marker(spec: &ServerSpec, repo_root: &Path) -> bool {
    spec.root_markers.is_empty()
        || spec
            .root_markers
            .iter()
            .any(|marker| repo_root.join(marker).exists())
}
