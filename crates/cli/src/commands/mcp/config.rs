//! Configuration and deny-first tool mask types for `kiban mcp`.

use bok::Defaults;
use kiban_core::plan::Plan;
use serde::{Deserialize, Serialize};

/// Configurable settings for `kiban mcp` (`configure "mcp" { ... }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Defaults)]
#[serde(default)]
#[bok(defaults(file = "src/commands/mcp/default_config.toml"))]
pub struct McpConfig {
    /// Deny-first comma-separated tool mask (default `"*"`).
    pub tool_mask: String,
    /// Default token page budget for paged responses (`kiban_callers`).
    pub default_page_tokens: usize,
    /// Maximum symbol search hits returned per page.
    pub max_search_results: usize,
    /// Idle exit timeout in seconds for `kiban mcp --daemon` (`0` disables).
    pub daemon_idle_timeout_secs: u64,
    /// Maximum watched file paths across active daemon repositories.
    pub max_watched_paths: usize,
    /// Whether OS memory-pressure events reclaim warm daemon caches.
    pub reclaim_on_pressure: bool,
}

impl McpConfig {
    /// Parses overrides from a `configure "mcp" { ... }` JSON object.
    #[must_use]
    pub fn from_plan(plan: &Plan) -> Self {
        let Some(val) = plan.overrides.get("mcp").filter(|val| val.is_object()) else {
            return Self::default();
        };
        let defaults = Self::default();
        let mut cfg: Self = serde_json::from_value(val.clone()).unwrap_or_else(|_| {
            let mut fallback = defaults.clone();
            // Keep a valid tool_mask; fail closed to deny-all if malformed.
            if let Some(mask) = val.get("tool_mask") {
                fallback.tool_mask = mask.as_str().unwrap_or("-*").to_owned();
            }
            fallback
        });
        if cfg.default_page_tokens == 0 {
            cfg.default_page_tokens = defaults.default_page_tokens;
        }
        if cfg.max_search_results == 0 {
            cfg.max_search_results = defaults.max_search_results;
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

fn wildcard_match(pattern: &str, text: &str) -> bool {
    pattern == "*"
        || pattern
            .strip_suffix('*')
            .map_or_else(|| pattern == text, |prefix| text.starts_with(prefix))
}
