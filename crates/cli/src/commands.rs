//! Extra CLI command handlers kept outside `cli/`.

pub(crate) mod index_cache;
pub(crate) mod map;
pub(crate) mod preflight;

pub(crate) use self::map::run_map_cmd;
pub(crate) use self::preflight::run_preflight_cmd;
