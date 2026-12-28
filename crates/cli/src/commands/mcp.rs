//! Seven-tool symbolic MCP server (`kiban mcp [--dir <PATH>] [--tools <MASK>]`)
//! with disk `mtime` + `BLAKE3` freshness checks and deny-first tool masks.

mod schemas;
mod tools;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, BufRead as _, Write as _},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::UNIX_EPOCH,
};

use anyhow::Result;
use kiban_core::plan::Plan;
use kiban_engine::{
    files::{FileScope, discover_files},
    ignore_eval::filter_ignored_paths,
};
use kiban_index::{IndexConfig, WorkspaceIndex, default_index_file, extract_file_entry};
use kiban_syntax::{
    Parser,
    generated::{GeneratedFilterConfig, classify_generated},
    lang::Language,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use self::{
    schemas::{ALL_TOOL_NAMES, symbolic_tool_schemas},
    tools::dispatch_symbolic_tool,
};
use crate::{
    cli::{CliOutput, EmptyOutcome, McpArgs, build_app, execute, resolve_root},
    commands::index_cache::load_plan_or_default,
};

const DEFAULT_PAGE_TOKENS: usize = 1_200;
const DEFAULT_MAX_SEARCH_RESULTS: usize = 50;

/// Configurable settings for `kiban mcp` (`configure "mcp" { ... }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpConfig {
    /// Deny-first comma-separated tool mask (default `"*"`).
    pub tool_mask: String,
    /// Default token page budget for paged responses (`kiban_callers`).
    pub default_page_tokens: usize,
    /// Maximum symbol search hits returned per page.
    pub max_search_results: usize,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            tool_mask: "*".to_owned(),
            default_page_tokens: DEFAULT_PAGE_TOKENS,
            max_search_results: DEFAULT_MAX_SEARCH_RESULTS,
        }
    }
}

impl McpConfig {
    /// Parses overrides from a `configure "mcp" { ... }` JSON object.
    #[must_use]
    pub fn from_plan(plan: &Plan) -> Self {
        let mut cfg = Self::default();
        let Some(obj) = plan.overrides.get("mcp").and_then(Value::as_object) else {
            return cfg;
        };
        if let Some(mask) = obj.get("tool_mask").and_then(Value::as_str) {
            mask.clone_into(&mut cfg.tool_mask);
        }
        if let Some(tokens) = obj
            .get("default_page_tokens")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .filter(|&v| v > 0)
        {
            cfg.default_page_tokens = tokens;
        }
        if let Some(max_res) = obj
            .get("max_search_results")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .filter(|&v| v > 0)
        {
            cfg.max_search_results = max_res;
        }
        cfg
    }
}

/// Deny-first comma-separated tool mask (for example
/// `"-*,kiban_preflight,kiban_symbols"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolMask {
    clauses: Vec<(bool, String)>,
}

impl ToolMask {
    /// Parses a comma-separated allow/deny tool mask string.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        let mut clauses = Vec::new();
        for token in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(pattern) = token.strip_prefix('-') {
                clauses.push((false, pattern.trim().to_owned()));
            } else {
                let pattern = token.strip_prefix('+').unwrap_or(token).trim();
                clauses.push((true, pattern.to_owned()));
            }
        }
        Self { clauses }
    }

    /// Returns `true` when `tool_name` is permitted by this mask.
    #[must_use]
    pub fn allows(&self, tool_name: &str) -> bool {
        if self.clauses.is_empty() {
            return true;
        }
        let mut allowed = !self.clauses.first().is_some_and(|(is_allow, _)| *is_allow);
        for (is_allow, pat) in &self.clauses {
            if wildcard_match(pat, tool_name) {
                allowed = *is_allow;
            }
        }
        allowed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    mtime_nanos: u128,
    len: u64,
    hash: [u8; 32],
}

#[derive(Debug, Default)]
struct CachedWorkspace {
    index: WorkspaceIndex,
    stamps: BTreeMap<String, FileStamp>,
}

/// Stateful seven-tool symbolic MCP server with disk freshness checks and
/// deny-first hook tool masking.
#[derive(Debug)]
pub struct SymbolicMcpServer {
    default_root: PathBuf,
    config: McpConfig,
    mask: ToolMask,
    workspaces: Mutex<BTreeMap<PathBuf, CachedWorkspace>>,
}

impl SymbolicMcpServer {
    /// Creates a new symbolic MCP server rooted at `default_root`.
    #[must_use]
    pub fn new(default_root: PathBuf, config: McpConfig) -> Self {
        let mask = ToolMask::parse(&config.tool_mask);
        Self {
            default_root,
            config,
            mask,
            workspaces: Mutex::new(BTreeMap::new()),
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

    /// Handles one JSON-RPC 2.0 request and returns an optional response value.
    #[must_use]
    pub fn handle_message(&self, msg: &Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

        // Notifications omit `id` and expect no reply.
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

        match self.refresh_workspace(&root) {
            Ok((plan, index, refreshed_files)) => {
                match dispatch_symbolic_tool(
                    name,
                    &root,
                    &plan,
                    &index,
                    refreshed_files,
                    &args,
                    &self.config,
                ) {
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

    fn resolve_scoped_root(&self, args: &Value) -> Result<PathBuf, String> {
        let Some(raw) = args.get("dir").and_then(Value::as_str) else {
            return Ok(self.default_root.clone());
        };
        let base = self
            .default_root
            .canonicalize()
            .unwrap_or_else(|_| self.default_root.clone());
        let raw_path = PathBuf::from(raw);
        let candidate = if raw_path.is_absolute() { raw_path } else { base.join(raw_path) };
        let canonical = candidate
            .canonicalize()
            .map_err(|err| format!("invalid dir {raw:?}: {err}"))?;
        if !canonical.starts_with(&base) {
            return Err(format!("dir {raw:?} is outside server root"));
        }
        Ok(canonical)
    }

    fn refresh_workspace(&self, repo_root: &Path) -> Result<(Plan, WorkspaceIndex, usize)> {
        let plan = load_plan_or_default(repo_root)?;
        let canonical = repo_root
            .canonicalize()
            .unwrap_or_else(|_| repo_root.to_path_buf());
        let mut ws = self
            .workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&canonical)
            .unwrap_or_else(|| {
                let loaded = default_index_file(repo_root)
                    .as_deref()
                    .map_or_else(WorkspaceIndex::new, WorkspaceIndex::load_cache);
                CachedWorkspace {
                    index: loaded,
                    stamps: BTreeMap::new(),
                }
            });
        let refreshed = sync_cached_workspace(repo_root, &plan, &mut ws)?;
        let index = ws.index.clone();
        self.workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(canonical, ws);
        Ok((plan, index, refreshed))
    }
}

fn sync_cached_workspace(repo_root: &Path, plan: &Plan, ws: &mut CachedWorkspace) -> Result<usize> {
    let discovered = discover_files(repo_root, &plan.repo.generated, &FileScope::All)?;
    let rel_paths: Vec<String> = discovered.iter().map(|f| f.display_path.clone()).collect();
    let (ignored_flags, _audit) = filter_ignored_paths(&rel_paths, &plan.ignore)?;
    let gen_cfg = GeneratedFilterConfig::default();
    let idx_cfg = IndexConfig::default();

    let mut seen = BTreeSet::new();
    let mut refreshed = 0usize;
    let mut parser = Parser::new();

    for (file, ignored) in discovered.into_iter().zip(ignored_flags) {
        if ignored {
            continue;
        }
        let Some(lang) = Language::from_path(&file.path) else {
            continue;
        };
        if !is_code_language(lang) {
            continue;
        }
        seen.insert(file.display_path.clone());

        let Ok(meta) = fs::metadata(&file.path) else {
            continue;
        };
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        let len = meta.len();

        if let Some(prev) = ws.stamps.get(&file.display_path)
            && prev.mtime_nanos == mtime_nanos
            && prev.len == len
            && ws.index.get_by_path(&file.display_path).is_some()
        {
            continue;
        }

        let Ok(bytes) = fs::read(&file.path) else {
            continue;
        };
        let hash = *blake3::hash(&bytes).as_bytes();
        let same_content = ws
            .index
            .get_by_path(&file.display_path)
            .is_some_and(|existing| existing.content_hash == hash);

        ws.stamps.insert(
            file.display_path.clone(),
            FileStamp {
                mtime_nanos,
                len,
                hash,
            },
        );
        if same_content {
            continue;
        }
        if classify_generated(&file.display_path, &bytes, &gen_cfg).is_some() {
            if ws.index.remove_file(&file.display_path) {
                refreshed += 1;
            }
            continue;
        }
        if parser.set_language(&lang.grammar()).is_err() {
            continue;
        }
        if let Some(tree) = parser.parse(&bytes, None) {
            let entry = extract_file_entry(&file.display_path, lang, &tree, &bytes, &idx_cfg);
            let _ = ws.index.upsert_entry(entry);
            refreshed += 1;
        }
    }

    let stale: Vec<String> = ws
        .index
        .entries()
        .filter(|entry| !seen.contains(&entry.path))
        .map(|entry| entry.path.clone())
        .collect();
    for path in stale {
        let _ = ws.stamps.remove(&path);
        if ws.index.remove_file(&path) {
            refreshed += 1;
        }
    }

    if refreshed > 0
        && let Some(cache_path) = default_index_file(repo_root)
    {
        let _ = ws.index.save_cache(&cache_path);
    }

    Ok(refreshed)
}

pub(crate) fn run_mcp_cmd(args: McpArgs) -> Result<CliOutput> {
    let repo_root = resolve_root(args.dir)?;
    let plan = load_plan_or_default(&repo_root).unwrap_or_default();
    let mut cfg = McpConfig::from_plan(&plan);
    if let Some(mask) = args.tools {
        cfg.tool_mask = mask;
    }
    let server = SymbolicMcpServer::new(repo_root, cfg);
    server.serve_stdio()?;
    Ok(CliOutput::Empty(EmptyOutcome::default()))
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

fn wildcard_match(pattern: &str, text: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix('*') {
        return text.starts_with(prefix);
    }
    pattern == text
}

const fn is_code_language(lang: Language) -> bool {
    matches!(
        lang,
        Language::Rust
            | Language::TypeScript
            | Language::Tsx
            | Language::Go
            | Language::Swift
            | Language::Bash
            | Language::Luau
            | Language::Nix
    )
}
