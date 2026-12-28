//! Handler for `kiban map`.

use anyhow::Result;
use kiban_map::{CollisionConfig, MapConfig, MapQuery, build_map_report};

use crate::{
    cli::{CliOutput, MapArgs, resolve_root},
    commands::index_cache::{load_or_refresh_index, load_plan_or_default},
};

pub(crate) fn run_map_cmd(args: MapArgs) -> Result<CliOutput> {
    let repo_root = resolve_root(args.dir)?;
    let nested_ignore = args.nested_ignore.resolve_override()?;
    let mut plan = load_plan_or_default(&repo_root)?;
    plan.ignore.apply_nested_override(&nested_ignore);

    let mut map_cfg = match plan.overrides.get("map") {
        Some(val) => MapConfig::from_json_override(val)?,
        None => MapConfig::default(),
    };
    let mut col_cfg = match plan.overrides.get("collisions") {
        Some(val) => CollisionConfig::from_json_override(val)?,
        None => CollisionConfig::default(),
    };

    if let Some(min_score) = args.collision_min_score {
        col_cfg.min_score = min_score;
    }
    if args.include_tests {
        col_cfg.include_tests = true;
    }
    if args.no_hotspots {
        map_cfg.hotspots_limit = 0;
    }

    let (index, _warmth) = load_or_refresh_index(&repo_root, &plan)?;
    let mut query = MapQuery {
        include_hotspots: !args.no_hotspots,
        ..MapQuery::default()
    };
    if let Some(tokens) = args.tokens {
        query.tokens = Some(tokens);
    }
    if !args.focus.is_empty() {
        query.focus = args.focus;
    }
    if !args.mention.is_empty() {
        query.mentioned = args.mention;
    }
    if let Some(file_context) = args.file_context {
        query.file_context = Some(file_context);
    }
    if let Some(module_api) = args.module_api {
        query.module_api = Some(module_api);
    }

    let report = build_map_report(&index, &map_cfg, &col_cfg, &query);
    Ok(CliOutput::Map(Box::new(report)))
}
