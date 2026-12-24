//! Extra CLI command handlers kept outside `cli/`.

pub(crate) mod arch;
pub(crate) mod authoring;
pub(crate) mod index_cache;
pub(crate) mod lsp_bridge;
pub(crate) mod map;
pub(crate) mod mcp;
pub(crate) mod preflight;
pub(crate) mod refactor;
pub(crate) mod stm;

pub(crate) use self::arch::{
    ArchOutcome, CheckDiffTarget, DsmOutcome, run_arch_cmd, run_arch_for_check,
};
pub(crate) use self::authoring::{
    AstOutcome, LuauApiOutcome, TestRuleOutcome, run_ast_cmd, run_luau_api_cmd, run_test_rule_cmd,
};
pub(crate) use self::lsp_bridge::enrich_check_report;
pub(crate) use self::map::run_map_cmd;
pub(crate) use self::mcp::run_mcp_cmd;
pub use self::mcp::{McpConfig, SymbolicMcpServer, ToolMask};
pub(crate) use self::preflight::run_preflight_cmd;
pub(crate) use self::refactor::{RefactorCliOutcome, run_refactor_cmd};
pub(crate) use self::stm::{SearchOutcome, run_rewrite_cmd, run_search_cmd};
