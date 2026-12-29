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

#[cfg(feature = "mcp-daemon")]
pub use self::mcp::daemon as mcp_daemon;
#[cfg(feature = "mcp-daemon")]
pub use self::mcp::daemon::{McpDaemonConfig, McpDaemonError, ServeMode};
pub use self::mcp::{
    CacheStats, McpConfig, McpServiceOutcome, PressureAction, ServiceMechanism, SymbolicMcpServer,
    ToolMask,
};
pub(crate) use self::{
    arch::{
        ArchCheckOptions, ArchOutcome, CheckDiffTarget, DsmOutcome, run_arch_cmd,
        run_arch_for_check,
    },
    authoring::{
        AstOutcome, LuauApiOutcome, TestRuleOutcome, run_ast_cmd, run_luau_api_cmd,
        run_test_rule_cmd,
    },
    lsp_bridge::enrich_check_report,
    map::run_map_cmd,
    mcp::run_mcp_cmd,
    preflight::run_preflight_cmd,
    refactor::{ExtractFileCliOutcome, RefactorCliOutcome, run_refactor_cmd},
    stm::{SearchOutcome, run_rewrite_cmd, run_search_cmd},
};
