use std::{collections::BTreeSet, fs};

use kiban::{
    core::{
        diagnostic::OutputFormat,
        luau_api::{
            LUAU_TABLES, PHASE1_FUNCTIONS, PHASE2_GLOBALS, find_table, render_std_luau_defs,
        },
        pack::{BUILTIN_PACKS, BuiltinPackSource},
        plan::{
            AuditLevel, BoundaryEnforcement, CompilerJsonFormat, ImportComparator,
            ImportGroupStrategy, ImportSortMode, ReexportPolicy, Severity, TargetOs,
            VisibilityPromotion,
        },
    },
    engine::structure::BaselineFile,
    luau::{
        sandbox::evaluate_plan,
        worker::{LuauCheckRequest, Phase2Budget, run_luau_checks},
    },
};
use serde_json::Value;

use crate::common::{fixture_dir, repo_root};

#[test]
fn baseline_schema_matches_baseline_file_serde_keys() {
    let schema_text = BaselineFile::render_json_schema();
    let schema: Value = serde_json::from_str(&schema_text).expect("valid baseline JSON Schema");
    assert_eq!(schema["additionalProperties"], Value::Bool(false));

    let schema_keys: BTreeSet<String> = schema["properties"]
        .as_object()
        .expect("properties object")
        .keys()
        .cloned()
        .collect();

    let serialized = serde_json::to_value(BaselineFile::default()).expect("serialize BaselineFile");
    let struct_keys: BTreeSet<String> = serialized
        .as_object()
        .expect("BaselineFile JSON object")
        .keys()
        .cloned()
        .collect();

    assert_eq!(
        schema_keys, struct_keys,
        "baseline.schema.json properties must match BaselineFile serde keys"
    );

    let rejected = serde_json::from_str::<BaselineFile>(r#"{"unknown": {}}"#);
    assert!(
        rejected.is_err(),
        "BaselineFile must reject unknown fields to match additionalProperties = false"
    );
}

fn assert_luau_literals<T, E>(
    defs: &str,
    type_name: &str,
    literals: &[&str],
    parse: fn(&str) -> Result<T, E>,
) {
    for literal in literals {
        assert!(
            parse(literal).is_ok(),
            "{type_name}::parse must accept {literal:?}"
        );
        assert!(
            defs.contains(&format!(r#""{literal}""#)),
            "std.d.luau must include {type_name} literal {literal:?}"
        );
    }
}

#[test]
fn enum_luau_literals_round_trip_and_appear_in_std_defs() {
    let defs = render_std_luau_defs();

    assert_luau_literals(&defs, "Severity", Severity::LUAU_LITERALS, Severity::parse);
    assert_luau_literals(&defs, "TargetOs", TargetOs::LUAU_LITERALS, TargetOs::parse);
    assert_luau_literals(
        &defs,
        "OutputFormat",
        OutputFormat::LUAU_LITERALS,
        OutputFormat::parse,
    );
    assert_luau_literals(
        &defs,
        "AuditLevel",
        AuditLevel::LUAU_LITERALS,
        AuditLevel::parse,
    );
    assert_luau_literals(
        &defs,
        "CompilerJsonFormat",
        CompilerJsonFormat::LUAU_LITERALS,
        CompilerJsonFormat::parse,
    );
    assert_luau_literals(
        &defs,
        "ReexportPolicy",
        ReexportPolicy::LUAU_LITERALS,
        ReexportPolicy::parse,
    );
    assert_luau_literals(
        &defs,
        "VisibilityPromotion",
        VisibilityPromotion::LUAU_LITERALS,
        VisibilityPromotion::parse,
    );
    assert_luau_literals(
        &defs,
        "BoundaryEnforcement",
        BoundaryEnforcement::LUAU_LITERALS,
        BoundaryEnforcement::parse,
    );
    assert_luau_literals(
        &defs,
        "ImportGroupStrategy",
        ImportGroupStrategy::LUAU_LITERALS,
        ImportGroupStrategy::parse,
    );
    assert_luau_literals(
        &defs,
        "ImportSortMode",
        ImportSortMode::LUAU_LITERALS,
        ImportSortMode::parse,
    );
    assert_luau_literals(
        &defs,
        "ImportComparator",
        ImportComparator::LUAU_LITERALS,
        ImportComparator::parse,
    );
}

#[test]
fn luau_runtime_bindings_match_host_api_descriptors() {
    let dir = fixture_dir("schema-ssot");
    let plan = evaluate_plan(&dir, &BuiltinPackSource).expect("plan");
    let diags = run_luau_checks(&LuauCheckRequest {
        repo_root: &dir,
        plan: &plan,
        pack_source: &BuiltinPackSource,
        check_ids: &["ssot/introspect".to_owned()],
        repo_files: &["kiban.luau".to_owned()],
        budget: Phase2Budget::default(),
    })
    .expect("run introspect check");

    assert_eq!(diags.len(), 1, "expected one introspection diagnostic");
    let snapshot: Value = serde_json::from_str(&diags[0].message).expect("parse snapshot json");

    let expected_ctx = table_field_set("CheckContext").expect("CheckContext table");
    let actual_ctx = json_string_set(&snapshot["ctx"]).expect("ctx string array");
    assert_eq!(
        actual_ctx, expected_ctx,
        "runtime CheckContext keys drifted from CheckContext descriptor"
    );

    let expected_proc_res = table_field_set("ProcResult").expect("ProcResult table");
    let actual_proc_res = json_string_set(&snapshot["proc_result"]).expect("proc_result array");
    assert_eq!(
        actual_proc_res, expected_proc_res,
        "runtime ProcResult keys drifted from ProcResult descriptor"
    );

    let phase2_map = snapshot["phase2"].as_object().expect("phase2 object");
    let actual_phase2_globals: BTreeSet<String> = phase2_map.keys().cloned().collect();
    let expected_phase2_globals: BTreeSet<String> = PHASE2_GLOBALS
        .iter()
        .map(|decl| decl.name.to_owned())
        .collect();
    assert_eq!(
        actual_phase2_globals, expected_phase2_globals,
        "runtime Phase 2 globals drifted from PHASE2_GLOBALS"
    );

    for decl in PHASE2_GLOBALS {
        let expected_methods = table_field_set(decl.table).expect("declared phase2 table");
        let actual_methods =
            json_string_set(&snapshot["phase2"][decl.name]).expect("phase2 method array");
        assert_eq!(
            actual_methods, expected_methods,
            "runtime methods on Phase 2 global {:?} drifted from table {:?}",
            decl.name, decl.table
        );
    }

    let phase1_map = snapshot["phase1_present"]
        .as_object()
        .expect("phase1_present object");
    let actual_phase1_names: BTreeSet<String> = phase1_map
        .iter()
        .filter_map(|(k, v)| v.as_bool().filter(|present| *present).map(|_| k.clone()))
        .collect();
    let expected_phase1_names: BTreeSet<String> = PHASE1_FUNCTIONS
        .iter()
        .map(|decl| decl.name.to_owned())
        .collect();
    assert_eq!(
        actual_phase1_names, expected_phase1_names,
        "runtime Phase 1 builder globals drifted from PHASE1_FUNCTIONS"
    );

    let defs = render_std_luau_defs();
    for table in LUAU_TABLES {
        assert!(
            defs.contains(&format!("export type {} = {{", table.name)),
            "std.d.luau missing exported table {}",
            table.name
        );
    }
}

fn table_field_set(table_name: &str) -> Option<BTreeSet<String>> {
    let table = find_table(table_name)?;
    Some(
        table
            .fields
            .iter()
            .map(|field| field.name.to_owned())
            .collect(),
    )
}

fn json_string_set(val: &Value) -> Option<BTreeSet<String>> {
    val.as_array()?
        .iter()
        .map(|entry| entry.as_str().map(str::to_owned))
        .collect()
}

#[test]
fn generated_pack_tables_match_catalog_toml() {
    let root = repo_root().expect("workspace root");
    let raw = fs::read_to_string(root.join("catalog/packs.toml")).expect("read catalog/packs.toml");
    let mut expected = BTreeSet::new();
    for line in raw.lines() {
        if let Some(rest) = line.trim().strip_prefix("name = ") {
            let name = rest.trim_matches('"');
            expected.insert(format!("@std/{name}"));
            expected.insert(name.to_owned());
        }
    }
    let actual: BTreeSet<String> = BUILTIN_PACKS.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(
        actual, expected,
        "crates/core/src/pack/generated.rs drifted from catalog/packs.toml; run `mise run codegen`"
    );
}
