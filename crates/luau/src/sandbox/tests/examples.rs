use kiban_core::{
    luau_api::render_luau_examples, pack::BuiltinPackSource, plan::GrammarsCliOverrides,
};
use serde_json::Value;

use super::fixture::SandboxDir;
use crate::sandbox::evaluate_plan;

#[test]
fn luau_api_examples_evaluate_cleanly_and_resolve_core_configs() {
    let dir = SandboxDir::new("luau-api-examples");
    let _ = dir.write(".kiban/init.luau", &render_luau_examples());

    let plan = evaluate_plan(dir.path(), &BuiltinPackSource)
        .expect("luau-api --examples must evaluate without errors");

    assert_eq!(
        plan.packs,
        vec!["@std/rust", "@std/shell"],
        "examples should load valid built-in packs"
    );
    assert_eq!(plan.rules.len(), 1, "examples should declare one rule");
    assert_eq!(plan.checks.len(), 1, "examples should declare one check");
    assert_eq!(plan.tools.len(), 1, "examples should declare one tool");
    assert_eq!(
        plan.components.len(),
        1,
        "examples should declare one component"
    );
    assert!(
        plan.profiles.contains_key("ci"),
        "examples should declare ci profile"
    );
    assert!(
        plan.overlays.contains_key("strict"),
        "examples should declare strict overlay"
    );
    assert!(
        plan.task_queue.is_enabled(),
        "examples should enable task_queue"
    );

    let grammars = plan
        .resolve_grammars_config(&GrammarsCliOverrides::default())
        .expect("examples grammars block must resolve cleanly");
    let sql = grammars.dynamic.get("sql").expect("sql dynamic grammar");
    assert_eq!(
        sql.ignored_nodes,
        vec!["comment"],
        "examples sql grammar must set ignore_node_kinds"
    );
    assert_eq!(
        sql.skipped_nodes,
        vec!["import_statement"],
        "examples sql grammar must set skip_node_kinds"
    );

    let size_budget = plan
        .resolve_size_budget()
        .expect("examples size_budget block must resolve cleanly");
    assert_eq!(
        size_budget.compression_level, 9,
        "examples size_budget compression_level"
    );
    let artifacts = plan
        .resolve_artifacts()
        .expect("examples artifacts block must resolve cleanly");
    assert_eq!(
        artifacts.scip,
        vec!["index.scip"],
        "examples artifacts scip path"
    );
    let imports = plan
        .resolve_imports_config()
        .expect("examples organize_imports block must resolve cleanly");
    assert!(
        imports.organize.enabled,
        "examples organize_imports enabled"
    );
    let extract = plan
        .resolve_extract_to_file_config()
        .expect("examples refactor.extract_to_file block must resolve cleanly");
    assert!(
        extract.preserve_headers,
        "examples extract_to_file preserve_headers"
    );
    let history = plan
        .resolve_history_config()
        .expect("examples history block must resolve cleanly");
    assert!(
        history.co_change.enabled,
        "examples history co_change enabled"
    );
}

#[test]
fn luau_api_examples_emit_valid_subsystem_configure_overrides() {
    let dir = SandboxDir::new("luau-api-examples-overrides");
    let _ = dir.write(".kiban/init.luau", &render_luau_examples());

    let plan = evaluate_plan(dir.path(), &BuiltinPackSource)
        .expect("luau-api --examples must evaluate without errors");

    let override_keys: Vec<&str> = plan.overrides.keys().map(String::as_str).collect();
    assert_eq!(
        override_keys,
        vec![
            "architecture",
            "duplicates",
            "history",
            "mcp",
            "refactor",
            "stm",
        ],
        "examples must register exact expected configure override keys"
    );

    let dup = plan
        .overrides
        .get("duplicates")
        .and_then(Value::as_object)
        .expect("examples must configure duplicates");
    assert_eq!(
        dup.get("warn_tokens").and_then(Value::as_u64),
        Some(24),
        "duplicates.warn_tokens"
    );
    assert_eq!(
        dup.get("warn_lines").and_then(Value::as_u64),
        Some(5),
        "duplicates.warn_lines"
    );
    assert_eq!(
        dup.get("tier3_min_sim")
            .and_then(Value::as_f64)
            .map(f64::to_bits),
        Some(0.75_f64.to_bits()),
        "duplicates.tier3_min_sim"
    );

    let arch = plan
        .overrides
        .get("architecture")
        .and_then(Value::as_object)
        .expect("examples must configure architecture");
    let layers = arch
        .get("layers")
        .and_then(Value::as_array)
        .expect("architecture.layers must be a list");
    assert_eq!(layers.len(), 1, "architecture.layers must have one entry");
    let first_layer = layers.first().expect("first architecture layer entry");
    assert_eq!(
        first_layer.get("name").and_then(Value::as_str),
        Some("layers"),
        "architecture layer entry name"
    );
    assert_eq!(
        first_layer
            .get("layers")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(3),
        "architecture layer globs count"
    );
}
