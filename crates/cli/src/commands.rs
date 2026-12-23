//! Extra CLI command handlers kept outside `cli/`.

pub(crate) mod arch;
pub(crate) mod index_cache;
pub(crate) mod map;
pub(crate) mod preflight;
pub(crate) mod stm;

pub(crate) use self::arch::{
    ArchOutcome, CheckDiffTarget, DsmOutcome, run_arch_cmd, run_arch_for_check,
};
pub(crate) use self::map::run_map_cmd;
pub(crate) use self::preflight::run_preflight_cmd;
pub(crate) use self::stm::{SearchOutcome, run_rewrite_cmd, run_search_cmd};
