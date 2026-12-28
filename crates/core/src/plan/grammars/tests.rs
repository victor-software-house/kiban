use std::path::{Path, PathBuf};

use rstest::rstest;
use serde_json::{Value, json};

use super::{
    AuditLevel, DynamicGrammarMode, GrammarLibrarySpec, GrammarsCliOverrides, GrammarsConfig,
    current_platform_key,
};
use crate::plan::Plan;

#[test]
fn grammars_config_defaults_and_platform_resolution() {
    let cfg = GrammarsConfig::default();
    assert!(cfg.is_default(), "default grammars config is empty");
    assert!(cfg.search_paths.is_empty(), "search_paths empty by default");
    assert!(cfg.dynamic.is_empty(), "dynamic map empty by default");
    assert_eq!(cfg.on_missing, AuditLevel::Warn, "on_missing defaults warn");
    assert_eq!(
        cfg.on_abi_mismatch,
        AuditLevel::Warn,
        "on_abi_mismatch defaults warn"
    );
    assert!(!cfg.disable_dynamic, "disable_dynamic defaults false");
    assert!(
        !current_platform_key().is_empty(),
        "platform key is populated"
    );

    let targets = GrammarLibrarySpec::Targets(
        [
            (
                "darwin_arm64".to_owned(),
                "grammars/darwin/sql.dylib".to_owned(),
            ),
            (
                "linux_x64".to_owned(),
                "grammars/linux/libsql.so".to_owned(),
            ),
        ]
        .into_iter()
        .collect(),
    );
    assert_eq!(
        targets.resolve_for_platform("linux_x64"),
        Some("grammars/linux/libsql.so"),
        "matches configured target"
    );
    assert_eq!(
        targets.resolve_for_platform("windows_x64"),
        None,
        "returns None for unconfigured target"
    );
}

#[test]
fn grammars_config_accepts_luau_empty_tables_and_cli_overrides() {
    let payload = json!({
        "search_paths": [".kiban/grammars"],
        "on_missing": "warn",
        "on_abi_mismatch": "error",
        "dynamic": {
            "SQL": {
                "library": {
                    "darwin_arm64": "libtree_sitter_sql.dylib",
                    "linux_x64": "libtree_sitter_sql.so",
                },
                "extensions": ["sql"],
                "filenames": {},
                "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                "statement_containers": ["program", "select_statement"],
                "comment_prefixes": ["--"],
                "delimiter_kinds": [",", ";"],
                "ignore_node_kinds": {},
            }
        }
    });

    let mut plan = Plan::default();
    plan.overrides.insert("grammars".to_owned(), payload);

    let cli = GrammarsCliOverrides {
        grammar_dirs: vec![PathBuf::from("/opt/grammars")],
        mode: DynamicGrammarMode::Inherit,
        on_missing: Some(AuditLevel::Error),
    };
    let resolved = plan
        .resolve_grammars_config(&cli)
        .expect("valid grammars config");

    assert_eq!(
        resolved.search_paths,
        vec!["/opt/grammars", ".kiban/grammars"],
        "CLI --grammar-dir prepends before config search_paths"
    );
    assert_eq!(
        resolved.on_missing,
        AuditLevel::Error,
        "CLI --on-missing-grammar overrides config"
    );
    assert_eq!(
        resolved.on_abi_mismatch,
        AuditLevel::Error,
        "config on_abi_mismatch preserved"
    );

    let sql = resolved
        .dynamic
        .get("sql")
        .expect("normalized lowercase id");
    assert_eq!(
        sql.effective_symbol("sql"),
        "tree_sitter_sql",
        "default C symbol"
    );
    assert!(
        sql.filenames.is_empty(),
        "Luau empty table deserializes to Vec::new"
    );
    assert!(sql.ignored_nodes.is_empty(), "empty ignore_node_kinds");
    assert!(sql.matches_path(Path::new("migrations/001.sql")));
    assert!(!sql.matches_path(Path::new("src/main.rs")));

    let disabled = plan
        .resolve_grammars_config(&GrammarsCliOverrides {
            mode: DynamicGrammarMode::Disabled,
            ..GrammarsCliOverrides::default()
        })
        .expect("disable_dynamic override");
    assert!(
        disabled.disable_dynamic,
        "--no-dynamic-grammars sets disable_dynamic"
    );
}

#[test]
fn grammars_merge_preserves_explicit_scalars_when_omitted_in_later_layer() {
    let first = GrammarsConfig::from_json_override(&json!({
        "search_paths": [".kiban/a"],
        "on_missing": "error",
        "on_abi_mismatch": "error",
        "disable_dynamic": true,
    }))
    .expect("first grammars layer");
    let second = GrammarsConfig::from_json_override(&json!({
        "search_paths": [".kiban/b"],
        "dynamic": {
            "sql": { "library": "libsql.so", "extensions": ["sql"] }
        }
    }))
    .expect("second grammars layer omitting scalars");

    let mut merged = first;
    merged.merge_from(second);
    assert_eq!(merged.search_paths, vec![".kiban/a", ".kiban/b"]);
    assert_eq!(
        merged.on_missing,
        AuditLevel::Error,
        "omitted on_missing must not reset earlier explicit value"
    );
    assert_eq!(
        merged.on_abi_mismatch,
        AuditLevel::Error,
        "omitted on_abi_mismatch must not reset earlier explicit value"
    );
    assert!(
        merged.disable_dynamic,
        "omitted disable_dynamic must preserve earlier true"
    );
    assert!(merged.dynamic.contains_key("sql"));

    let reenable = GrammarsConfig::from_json_override(&json!({
        "disable_dynamic": false,
        "on_missing": "ignore",
    }))
    .expect("explicit scalar override");
    merged.merge_from(reenable);
    assert!(
        !merged.disable_dynamic,
        "explicit disable_dynamic=false overrides earlier true"
    );
    assert_eq!(
        merged.on_missing,
        AuditLevel::Ignore,
        "explicit on_missing overrides earlier value"
    );
    assert_eq!(
        merged.on_abi_mismatch,
        AuditLevel::Error,
        "still preserves omitted on_abi_mismatch"
    );

    let same_values = GrammarsConfig {
        search_paths: merged.search_paths.clone(),
        dynamic: merged.dynamic.clone(),
        on_missing: AuditLevel::Ignore,
        on_abi_mismatch: AuditLevel::Error,
        ..GrammarsConfig::default()
    };
    assert_eq!(
        merged, same_values,
        "PartialEq compares semantic fields, ignoring internal explicit-scalar tracking"
    );
    assert_ne!(merged, GrammarsConfig::default());
}

#[rstest]
#[case::non_object(json!("bad"))]
#[case::unknown_top_field(json!({"unknown_key": true}))]
#[case::non_empty_map_for_vec(json!({"search_paths": {"a": "b"}}))]
#[case::bad_lang_id(json!({"dynamic": {"1bad": {"library": "a.so"}}}))]
#[case::empty_library_path(json!({"dynamic": {"sql": {"library": "  "}}}))]
#[case::empty_target_map(json!({"dynamic": {"sql": {"library": {}}}}))]
#[case::bad_sha256_len(json!({"dynamic": {"sql": {"library": "a.so", "sha256": "abcd"}}}))]
#[case::bad_sha256_chars(json!({"dynamic": {"sql": {"library": "a.so", "sha256": "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"}}}))]
#[case::empty_symbol(json!({"dynamic": {"sql": {"library": "a.so", "symbol": " "}}}))]
#[case::empty_extension_entry(json!({"dynamic": {"sql": {"library": "a.so", "extensions": [""]}}}))]
#[case::unknown_dynamic_field(json!({"dynamic": {"sql": {"library": "a.so", "bogus": 1}}}))]
fn grammars_config_rejects_invalid_inputs(#[case] payload: Value) {
    assert!(
        GrammarsConfig::from_json_override(&payload).is_err(),
        "invalid grammars payload must fail: {payload}"
    );
}
