//! Language server bridge settings, surface modes, and typed overlays.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use kiban_core::define_overlay_struct;
use kiban_core::error::KibanError;
use kiban_core::plan::{MergedMap, Plan};
use kiban_core::trust::TrustLevel;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::encoding::OffsetEncoding;

/// Default startup timeout for a language server in milliseconds.
pub const DEFAULT_STARTUP_TIMEOUT_MS: u64 = 5_000;
/// Default per-request timeout for a language server in milliseconds.
pub const DEFAULT_REQUEST_TIMEOUT_MS: u64 = 2_000;
/// Default liveness probe timeout in milliseconds.
pub const DEFAULT_PROBE_TIMEOUT_MS: u64 = 1_500;
/// Minimum clamped timeout in milliseconds.
const MIN_TIMEOUT_MS: u64 = 50;

/// How a surface attaches to external language servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceMode {
    /// Never attach to or spawn external language servers.
    #[serde(alias = "disabled", alias = "none")]
    Off,
    /// Attach only to an already-running local socket; never cold-spawn stdio.
    #[serde(alias = "socket-only", alias = "socket")]
    SocketOnly,
    /// Attach to a warm socket when set, or lazily spawn an installed binary.
    #[serde(alias = "on", alias = "enabled")]
    Auto,
}

/// Command surface requesting Layer-2 semantic enrichment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionSurface {
    /// One-shot `kiban check` or `kiban arch` run.
    CliCheck,
    /// One-shot `kiban preflight` run.
    CliPreflight,
    /// Explicit `kiban refactor` run.
    CliRefactor,
    /// Long-lived `kiban mcp` session.
    McpSession,
    /// Editor-started `kiban lsp` server (only surface subject to workspace
    /// trust).
    LspServer,
}

/// Command-line override flag state (`--lsp`, `--deep`, or `--no-lsp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliLspOverride {
    /// Use the surface default or `.kiban/init.luau` setting.
    Inherit,
    /// Force `Auto` mode (`--lsp` or `--deep`).
    ForceAuto,
    /// Force `Off` mode (`--no-lsp`).
    ForceOff,
}

define_overlay_struct! {
    /// Per-server capability toggles configured in `.kiban/init.luau`.
    #[derive(Copy)]
    pub struct FeatureMask / FeatureMaskOverlay {
        /// Allow `textDocument/semanticTokens/full` queries.
        pub semantic_tokens: bool => bool = true,
        /// Allow `textDocument/hover`, `definition`, and `inlayHint` queries.
        #[serde(rename = "types")]
        pub type_queries: bool => bool = true,
        /// Allow `textDocument/references` queries.
        pub references: bool => bool = true,
        /// Allow `callHierarchy/{incoming,outgoing}Calls` queries.
        pub call_hierarchy: bool => bool = true,
        /// Allow `textDocument/diagnostic` pull queries.
        pub diagnostics: bool => bool = true,
    }
}

impl Eq for FeatureMask {}
impl Eq for FeatureMaskOverlay {}

/// Nested `binary = { path = "..." }` override table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BinarySpec {
    /// Explicit binary path checked before toolchain and `PATH` lookup.
    pub path: Option<String>,
}

define_overlay_struct! {
    /// One resolved language server specification ready for discovery or launch.
    pub struct ServerSpec / ServerOverlay {
        /// Unique server ID (for example `"rust-analyzer"` or `"custom-ts"`).
        pub id: String => String = String::new(),
        /// Language keys served by this entry (for example `"rust"`, `"ts"`).
        pub languages: Vec<String> => Vec<String> = Vec::new(),
        /// Executable name on `PATH` when no explicit `binary_path` is set.
        pub cmd: String => String = String::new(),
        /// Nested `binary = { path = "..." }` override.
        pub binary: Option<BinarySpec> => BinarySpec = None,
        /// Explicit binary path override (checked first before toolchain or `PATH`).
        pub binary_path: Option<String> => String = None,
        /// Arguments passed to the child process.
        pub args: Vec<String> => Vec<String> = Vec::new(),
        /// Extra environment variables merged into the child process.
        pub env: MergedMap<String> => BTreeMap<String, String> = MergedMap::default(),
        /// Optional warm socket endpoint (`unix:///path` or `tcp://127.0.0.1:port`).
        pub socket: Option<String> => String = None,
        /// Allow non-loopback network endpoints when explicitly opted in.
        pub allow_remote_tcp: bool => bool = false,
        /// Files or directories that mark a valid project root for this server.
        pub root_markers: Vec<String> => Vec<String> = Vec::new(),
        /// Arbitrary JSON object sent in `initialize.initializationOptions`.
        pub initialization_options: Value => Value = Value::Object(Map::new()),
        /// Per-endpoint feature toggles.
        pub features: FeatureMask => FeatureMaskOverlay = FeatureMask::default(),
        /// Optional preferred offset encoding override.
        pub offset_encoding: Option<OffsetEncoding> => OffsetEncoding = None,
        /// Startup handshake timeout in milliseconds.
        pub startup_timeout_ms: u64 => u64 = DEFAULT_STARTUP_TIMEOUT_MS,
        /// Per-request timeout in milliseconds.
        pub request_timeout_ms: u64 => u64 = DEFAULT_REQUEST_TIMEOUT_MS,
        /// Liveness probe timeout in milliseconds.
        pub probe_timeout_ms: u64 => u64 = DEFAULT_PROBE_TIMEOUT_MS,
    }
}

impl Eq for ServerSpec {}
impl Eq for ServerOverlay {}

impl ServerSpec {
    /// Creates a minimal specification with default timeouts and all features
    /// enabled.
    #[must_use]
    pub fn new(id: &str, languages: &[&str], cmd: &str, args: &[&str], markers: &[&str]) -> Self {
        Self {
            id: id.to_owned(),
            languages: languages.iter().map(|s| (*s).to_owned()).collect(),
            cmd: cmd.to_owned(),
            args: args.iter().map(|s| (*s).to_owned()).collect(),
            root_markers: markers.iter().map(|s| (*s).to_owned()).collect(),
            ..Self::default()
        }
    }

    /// Applies ordered [`ServerOverlay`] layers (`builtin` -> `registry_file`
    /// -> `.kiban/init.luau`) over defaults and clamps timers.
    #[must_use]
    pub fn from_overlays(
        id: &str,
        overlays: impl IntoIterator<Item = ServerOverlay>,
        startup_ms: u64,
        request_ms: u64,
    ) -> Self {
        let base = Self {
            id: id.to_owned(),
            cmd: id.to_owned(),
            startup_timeout_ms: startup_ms.max(MIN_TIMEOUT_MS),
            request_timeout_ms: request_ms.max(MIN_TIMEOUT_MS),
            ..Self::default()
        };
        let mut resolved = overlays.into_iter().fold(base, Self::with_overlay);
        id.clone_into(&mut resolved.id);
        resolved.startup_timeout_ms = resolved.startup_timeout_ms.max(MIN_TIMEOUT_MS);
        resolved.request_timeout_ms = resolved.request_timeout_ms.max(MIN_TIMEOUT_MS);
        resolved.probe_timeout_ms = resolved.probe_timeout_ms.max(MIN_TIMEOUT_MS);
        resolved
    }

    /// Returns the explicit binary path from either `binary.path` or
    /// `binary_path`.
    #[must_use]
    pub fn explicit_binary_path(&self) -> Option<&str> {
        self.binary
            .as_ref()
            .and_then(|b| b.path.as_deref())
            .or(self.binary_path.as_deref())
    }
}

/// Top-level configuration for Layer-2 language server enrichment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LspBridgeConfig {
    /// Master enable switch.
    pub enabled: bool,
    /// Activation mode for one-shot commands (`kiban check`, `kiban
    /// preflight`).
    pub cli_mode: SurfaceMode,
    /// Activation mode for `kiban refactor`.
    pub refactor_mode: SurfaceMode,
    /// Activation mode for long-lived sessions (`kiban lsp`, `kiban mcp`).
    pub session_mode: SurfaceMode,
    /// Optional external TOML registry file merged over built-in defaults.
    pub registry_file: Option<String>,
    /// Per-language server override lists supporting `"!id"` and `"..."`.
    pub language_servers: BTreeMap<String, Vec<String>>,
    /// Per-server typed overlays keyed by server ID.
    pub servers: BTreeMap<String, ServerOverlay>,
    /// Global default startup timeout in milliseconds.
    pub startup_timeout_ms: u64,
    /// Global default per-request timeout in milliseconds.
    pub request_timeout_ms: u64,
}

impl Default for LspBridgeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            cli_mode: SurfaceMode::SocketOnly,
            refactor_mode: SurfaceMode::Auto,
            session_mode: SurfaceMode::Auto,
            registry_file: None,
            language_servers: BTreeMap::new(),
            servers: BTreeMap::new(),
            startup_timeout_ms: DEFAULT_STARTUP_TIMEOUT_MS,
            request_timeout_ms: DEFAULT_REQUEST_TIMEOUT_MS,
        }
    }
}

impl LspBridgeConfig {
    /// Builds [`LspBridgeConfig`] from `configure "lsp_clients" { ... }` or
    /// `configure "lsp_bridge" { ... }` in a [`Plan`].
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] when an override has an invalid shape or
    /// unknown field.
    pub fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        let raw = plan
            .overrides
            .get("lsp_clients")
            .or_else(|| plan.overrides.get("lsp_bridge"));
        let Some(val) = raw else {
            return Ok(Self::default());
        };
        Self::from_json_override(val)
    }

    /// Parses a typed configuration table decoded from `.kiban/init.luau`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] when any field is unknown or invalid.
    pub fn from_json_override(val: &Value) -> Result<Self, KibanError> {
        if !val.is_object() {
            return Err(KibanError::Plan(
                "`lsp_clients` override must be a table".to_owned(),
            ));
        }
        let mut cfg: Self = serde_json::from_value(val.clone())
            .map_err(|err| KibanError::Plan(format!("invalid `lsp_clients` override: {err}")))?;
        cfg.startup_timeout_ms = cfg.startup_timeout_ms.max(MIN_TIMEOUT_MS);
        cfg.request_timeout_ms = cfg.request_timeout_ms.max(MIN_TIMEOUT_MS);
        cfg.language_servers = cfg
            .language_servers
            .into_iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), v))
            .collect();
        Ok(cfg)
    }

    /// Resolves the effective activation mode for `surface` and CLI flags.
    #[must_use]
    pub const fn effective_mode(
        &self,
        surface: ExecutionSurface,
        cli_override: CliLspOverride,
    ) -> SurfaceMode {
        if !self.enabled {
            return SurfaceMode::Off;
        }
        match cli_override {
            CliLspOverride::ForceOff => SurfaceMode::Off,
            CliLspOverride::ForceAuto => SurfaceMode::Auto,
            CliLspOverride::Inherit => match surface {
                ExecutionSurface::CliCheck | ExecutionSurface::CliPreflight => self.cli_mode,
                ExecutionSurface::CliRefactor => self.refactor_mode,
                ExecutionSurface::McpSession | ExecutionSurface::LspServer => self.session_mode,
            },
        }
    }

    /// Returns whether spawning an external child process is permitted.
    ///
    /// Manual CLI runs never require workspace trust. Workspace trust applies
    /// only inside `kiban lsp`.
    #[must_use]
    pub const fn can_spawn_stdio(surface: ExecutionSurface, trust_level: TrustLevel) -> bool {
        match surface {
            ExecutionSurface::CliCheck
            | ExecutionSurface::CliPreflight
            | ExecutionSurface::CliRefactor
            | ExecutionSurface::McpSession => true,
            ExecutionSurface::LspServer => matches!(trust_level, TrustLevel::Trusted),
        }
    }

    /// Returns true if repo-local paths, env vars, and remote TCP are allowed.
    #[must_use]
    pub const fn can_use_repo_local_overrides(trust_level: TrustLevel) -> bool {
        matches!(trust_level, TrustLevel::Trusted)
    }
}
