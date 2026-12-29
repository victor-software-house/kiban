//! Configuration and deny-first tool mask types for `kiban mcp`.

use kiban_core::plan::Plan;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

const DEFAULT_PAGE_TOKENS: usize = 1_200;
const DEFAULT_MAX_SEARCH_RESULTS: usize = 50;
const DEFAULT_DAEMON_IDLE_TIMEOUT_SECS: u64 = 1_800;
const DEFAULT_MAX_WATCHED_PATHS: usize = 4_096;

const fn default_daemon_idle_timeout_secs() -> u64 {
    DEFAULT_DAEMON_IDLE_TIMEOUT_SECS
}

const fn default_max_watched_paths() -> usize {
    DEFAULT_MAX_WATCHED_PATHS
}

const fn default_reclaim_on_pressure() -> bool {
    true
}

/// Configurable settings for `kiban mcp` (`configure "mcp" { ... }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpConfig {
    /// Deny-first comma-separated tool mask (default `"*"`).
    pub tool_mask: String,
    /// Default token page budget for paged responses (`kiban_callers`).
    pub default_page_tokens: usize,
    /// Maximum symbol search hits returned per page.
    pub max_search_results: usize,
    /// Idle exit timeout in seconds for `kiban mcp --daemon` (`0` disables).
    #[serde(default = "default_daemon_idle_timeout_secs")]
    pub daemon_idle_timeout_secs: u64,
    /// Maximum watched file paths across active daemon repositories.
    #[serde(default = "default_max_watched_paths")]
    pub max_watched_paths: usize,
    /// Whether OS memory-pressure events reclaim warm daemon caches.
    #[serde(default = "default_reclaim_on_pressure")]
    pub reclaim_on_pressure: bool,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            tool_mask: "*".to_owned(),
            default_page_tokens: DEFAULT_PAGE_TOKENS,
            max_search_results: DEFAULT_MAX_SEARCH_RESULTS,
            daemon_idle_timeout_secs: DEFAULT_DAEMON_IDLE_TIMEOUT_SECS,
            max_watched_paths: DEFAULT_MAX_WATCHED_PATHS,
            reclaim_on_pressure: true,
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
        if let Some(tokens) = positive_usize(obj, "default_page_tokens") {
            cfg.default_page_tokens = tokens;
        }
        if let Some(max_res) = positive_usize(obj, "max_search_results") {
            cfg.max_search_results = max_res;
        }
        if let Some(idle_secs) = obj.get("daemon_idle_timeout_secs").and_then(Value::as_u64) {
            cfg.daemon_idle_timeout_secs = idle_secs;
        }
        if let Some(max_paths) = obj
            .get("max_watched_paths")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
        {
            cfg.max_watched_paths = max_paths;
        }
        if let Some(reclaim) = obj.get("reclaim_on_pressure").and_then(Value::as_bool) {
            cfg.reclaim_on_pressure = reclaim;
        }
        cfg
    }
}

fn positive_usize(obj: &Map<String, Value>, key: &str) -> Option<usize> {
    obj.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .filter(|&v| v > 0)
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

fn wildcard_match(pattern: &str, text: &str) -> bool {
    pattern == "*"
        || pattern
            .strip_suffix('*')
            .map_or_else(|| pattern == text, |prefix| text.starts_with(prefix))
}
