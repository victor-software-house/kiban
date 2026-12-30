//! MCP server for `kiban mcp` with warm repo caches and tool masks.

mod cache;
mod callers;
mod config;
#[cfg(feature = "mcp-daemon")]
pub mod daemon;
mod dispatch;
mod refactor_tools;
mod schemas;
mod service_outcome;
mod tools;

#[cfg(all(unix, feature = "mcp-daemon"))]
use std::sync::{Mutex, PoisonError};
use std::{
    io::{self, BufRead as _, Write as _},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::Result;
use serde_json::{Value, json};

#[cfg(all(unix, feature = "mcp-daemon"))]
use self::cache::WatchTracking;
pub(crate) use self::dispatch::run_mcp_cmd;
use self::{
    cache::WorkspaceCacheStore,
    callers::DriftCallSiteCache,
    schemas::{ALL_TOOL_NAMES, symbolic_tool_schemas},
    tools::{ToolDispatchContext, dispatch_symbolic_tool},
};
pub use self::{
    cache::{CacheStats, PressureAction},
    config::{McpConfig, ToolMask},
    service_outcome::{McpServiceOutcome, ServiceMechanism},
};
use crate::cli::{build_app, execute};
#[cfg(all(unix, feature = "mcp-daemon"))]
use crate::commands::mcp::daemon::watch::WorkspaceWatcher;

const MIN_RECLAIM_IDLE_TTL_SECS: u64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
enum RootScope {
    Confined(PathBuf),
    #[cfg(feature = "mcp-daemon")]
    PerUserDaemon {
        default_root: PathBuf,
    },
}

/// Stateful ten-tool symbolic MCP server with warm workspace caches and
/// deny-first hook tool masking.
#[derive(Debug)]
pub struct SymbolicMcpServer {
    scope: RootScope,
    config: McpConfig,
    mask: ToolMask,
    cache: Arc<WorkspaceCacheStore>,
    call_sites: Arc<DriftCallSiteCache>,
    #[cfg(all(unix, feature = "mcp-daemon"))]
    watcher: Mutex<Option<WorkspaceWatcher>>,
}

impl SymbolicMcpServer {
    /// Creates a symbolic MCP server confined to `default_root`.
    #[must_use]
    pub fn new(default_root: PathBuf, config: McpConfig) -> Self {
        let mask = ToolMask::parse(&config.tool_mask);
        Self {
            scope: RootScope::Confined(default_root),
            config,
            mask,
            cache: Arc::new(WorkspaceCacheStore::default()),
            call_sites: Arc::new(DriftCallSiteCache::default()),
            #[cfg(all(unix, feature = "mcp-daemon"))]
            watcher: Mutex::new(None),
        }
    }

    /// Creates a shared per-user MCP daemon server serving multiple
    /// repositories with isolated warm caches.
    #[cfg(feature = "mcp-daemon")]
    #[cfg_attr(docsrs, doc(cfg(feature = "mcp-daemon")))]
    #[must_use]
    pub fn new_daemon(default_root: PathBuf, config: McpConfig) -> Self {
        let mask = ToolMask::parse(&config.tool_mask);
        Self {
            scope: RootScope::PerUserDaemon { default_root },
            config,
            mask,
            cache: Arc::new(WorkspaceCacheStore::default()),
            call_sites: Arc::new(DriftCallSiteCache::default()),
            #[cfg(unix)]
            watcher: Mutex::new(None),
        }
    }

    /// Returns the list of tool names permitted by the mask.
    #[must_use]
    pub fn enabled_tools(&self) -> Vec<&'static str> {
        ALL_TOOL_NAMES
            .iter()
            .copied()
            .filter(|name| self.mask.allows(name))
            .collect()
    }

    /// Returns summary counters for warm workspace caches.
    #[must_use]
    pub fn cache_stats(&self) -> CacheStats {
        self.cache.stats()
    }

    /// Reclaims cached graphs, fragments, call sites, and idle workspaces
    /// according to `action`.
    #[must_use]
    pub fn reclaim_caches(&self, action: PressureAction) -> CacheStats {
        let idle_secs = self
            .config
            .daemon_idle_timeout_secs
            .max(MIN_RECLAIM_IDLE_TTL_SECS);
        self.call_sites.clear();
        let (stats, evicted) = self.cache.reclaim(action, Duration::from_secs(idle_secs));
        #[cfg(all(unix, feature = "mcp-daemon"))]
        if !evicted.is_empty() {
            let guard = self.watcher.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(watcher) = guard.as_ref() {
                watcher.unwatch_roots(evicted);
            }
        }
        #[cfg(not(all(unix, feature = "mcp-daemon")))]
        let _ = evicted;
        stats
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    const fn config(&self) -> &McpConfig {
        &self.config
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    fn attach_watcher(&self, watcher: WorkspaceWatcher) {
        let mut guard = self.watcher.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = Some(watcher);
        drop(guard);
        let tracking = if self.config.max_watched_paths > 0 {
            WatchTracking::Enabled
        } else {
            WatchTracking::Disabled
        };
        self.cache.set_watch_tracking(tracking);
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    fn detach_watcher(&self) {
        self.cache.set_watch_tracking(WatchTracking::Disabled);
        let old = {
            let mut guard = self.watcher.lock().unwrap_or_else(PoisonError::into_inner);
            guard.take()
        };
        drop(old);
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    fn shared_cache(&self) -> Arc<WorkspaceCacheStore> {
        Arc::clone(&self.cache)
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    fn shared_call_sites(&self) -> Arc<DriftCallSiteCache> {
        Arc::clone(&self.call_sites)
    }

    /// Handles one JSON-RPC 2.0 request and returns an optional response value.
    #[must_use]
    pub fn handle_message(&self, msg: &Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

        if id.is_none() && method.starts_with("notifications/") {
            return None;
        }
        let req_id = id.unwrap_or(Value::Null);

        match method {
            "initialize" => Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "kiban",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            })),
            "ping" => Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {}
            })),
            "kiban/daemonScope" => {
                let confined = match &self.scope {
                    RootScope::Confined(root) => {
                        let canonical = root.canonicalize().unwrap_or_else(|_| root.clone());
                        Some(canonical.display().to_string())
                    }
                    #[cfg(feature = "mcp-daemon")]
                    RootScope::PerUserDaemon { default_root: _ } => None,
                };
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": { "confinedRoot": confined }
                }))
            }
            "tools/list" => {
                let tools: Vec<Value> = symbolic_tool_schemas()
                    .into_iter()
                    .filter(|schema| {
                        schema
                            .get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|name| self.mask.allows(name))
                    })
                    .collect();
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": { "tools": tools }
                }))
            }
            "tools/call" => Some(self.handle_tool_call(&req_id, &params)),
            "resources/list" | "resources/read" => {
                build_app().mcp_server(execute).handle_message(msg).response
            }
            _ => Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": -32601,
                    "message": format!("method not found: {method}")
                }
            })),
        }
    }

    /// Serves newline-delimited JSON-RPC 2.0 requests over stdio until the
    /// stream closes.
    ///
    /// # Errors
    ///
    /// Returns an error if reading stdin or writing stdout fails.
    pub fn serve_stdio(&self) -> Result<()> {
        let stdin = io::stdin();
        let stdout = io::stdout();
        let mut out = stdout.lock();
        for line in stdin.lock().lines() {
            let line = line?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Value>(trimmed) {
                Ok(msg) => self.handle_message(&msg),
                Err(err) => Some(json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32700,
                        "message": format!("invalid JSON: {err}")
                    }
                })),
            };
            if let Some(resp) = reply {
                serde_json::to_writer(&mut out, &resp)?;
                out.write_all(b"\n")?;
                out.flush()?;
            }
        }
        Ok(())
    }

    fn resolve_tool_call<'a>(
        &self,
        params: &'a Value,
    ) -> Result<(&'a str, Value, PathBuf), String> {
        let name = match params.get("name").and_then(Value::as_str) {
            None => Err("missing tool name".to_owned()),
            Some(name) if !ALL_TOOL_NAMES.contains(&name) => Err(format!("unknown tool {name:?}")),
            Some(name) if !self.mask.allows(name) => {
                Err(format!("tool {name:?} is disabled by tool mask"))
            }
            Some(name) => Ok(name),
        }?;
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let root = self.resolve_scoped_root(&args)?;
        Ok((name, args, root))
    }

    fn handle_tool_call(&self, req_id: &Value, params: &Value) -> Value {
        let (name, args, root) = match self.resolve_tool_call(params) {
            Ok(resolved) => resolved,
            Err(msg) => return json_rpc_error(req_id, -32602, &msg),
        };

        match self.cache.refresh_workspace(&root) {
            Ok((snapshot, canonical)) => {
                #[cfg(all(unix, feature = "mcp-daemon"))]
                self.sync_workspace_watches(&canonical, snapshot.refreshed_files);
                #[cfg(not(all(unix, feature = "mcp-daemon")))]
                let _ = &canonical;
                let ctx = ToolDispatchContext {
                    repo_root: &root,
                    snapshot: &snapshot,
                    cache: &self.cache,
                    call_cache: &self.call_sites,
                    config: &self.config,
                };
                match dispatch_symbolic_tool(name, &args, &ctx) {
                    Ok((text, structured)) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "content": [{ "type": "text", "text": text }],
                            "structuredContent": structured,
                            "isError": false
                        }
                    }),
                    Err(err) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "content": [{ "type": "text", "text": err.to_string() }],
                            "isError": true
                        }
                    }),
                }
            }
            Err(err) => json_rpc_error(req_id, -32000, &err.to_string()),
        }
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    fn sync_workspace_watches(&self, canonical: &Path, refreshed_files: usize) {
        let targets = (refreshed_files > 0 || self.cache.needs_watch_registration(canonical))
            .then(|| self.cache.collect_watch_targets(canonical))
            .flatten();
        if let Some(targets) = targets {
            let guard = self.watcher.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(watcher) = guard.as_ref() {
                watcher.sync_workspace(canonical.to_path_buf(), targets);
            }
        }
    }

    fn resolve_scoped_root(&self, args: &Value) -> Result<PathBuf, String> {
        let default_root = match &self.scope {
            RootScope::Confined(root) => root,
            #[cfg(feature = "mcp-daemon")]
            RootScope::PerUserDaemon { default_root } => default_root,
        };
        let Some(raw) = args.get("dir").and_then(Value::as_str) else {
            return Ok(default_root.clone());
        };
        let (base, canonical) = resolve_dir_candidate(default_root, raw)?;
        match &self.scope {
            RootScope::Confined(_) => canonical
                .starts_with(&base)
                .then_some(canonical)
                .ok_or_else(|| format!("dir {raw:?} is outside server root")),
            #[cfg(feature = "mcp-daemon")]
            RootScope::PerUserDaemon { default_root: _ } => canonical
                .is_dir()
                .then_some(canonical)
                .ok_or_else(|| format!("dir {raw:?} is not a directory")),
        }
    }
}

fn resolve_dir_candidate(default_root: &Path, raw: &str) -> Result<(PathBuf, PathBuf), String> {
    let base = default_root
        .canonicalize()
        .unwrap_or_else(|_| default_root.to_path_buf());
    let raw_path = PathBuf::from(raw);
    let candidate = if raw_path.is_absolute() { raw_path } else { base.join(raw_path) };
    let canonical = candidate
        .canonicalize()
        .map_err(|err| format!("invalid dir {raw:?}: {err}"))?;
    Ok((base, canonical))
}

fn json_rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}
