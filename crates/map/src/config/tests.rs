use serde_json::json;

use super::{CollisionConfig, MapConfig, PreflightConfig, TokenCounterMode};

#[test]
fn map_config_parses_overrides_and_rejects_invalid_values() {
    let parsed = MapConfig::from_json_override(&json!({
        "damping": 0.9,
        "epsilon": 1e-5,
        "max_iters": 25,
        "default_tokens": 1024,
        "token_mode": "word_symbol",
        "compound_min_len": 10,
        "overdefined_max_definers": 3,
        "hotspots_limit": 5,
        "hotspots_min_callers": 3,
        "weights": {
            "mentioned": 12.0,
            "compound": 8.0,
            "private": 0.2,
            "overdefined": 0.05,
            "focus": 75.0,
            "explicit_edge": 3.0
        }
    }))
    .expect("valid map override");

    assert!((parsed.damping - 0.9).abs() < 1e-9, "damping applied");
    assert_eq!(parsed.default_tokens, 1024, "default_tokens applied");
    assert_eq!(
        parsed.token_mode,
        TokenCounterMode::WordSymbol,
        "token_mode applied"
    );
    assert!(
        (parsed.weights.focus - 75.0).abs() < 1e-9,
        "focus weight applied"
    );

    assert!(
        MapConfig::from_json_override(&json!({"damping": 1.0})).is_err(),
        "damping 1.0 rejected"
    );
    assert!(
        MapConfig::from_json_override(&json!({"unknown_key": 1})).is_err(),
        "unknown field rejected"
    );
    assert!(
        MapConfig::from_json_override(&json!({"weights": {"nope": 1.0}})).is_err(),
        "unknown weight field rejected"
    );
}

#[test]
fn collision_and_preflight_configs_parse_overrides_and_reject_unknowns() {
    let col = CollisionConfig::from_json_override(&json!({
        "min_score": 0.8,
        "strip_affixes": ["is_", "_helper"],
        "stopwords": ["new"],
        "include_tests": true,
        "allow": ["custom_ok"],
        "max_edits": 1,
        "min_stems": 2
    }))
    .expect("valid collision override");
    assert!((col.min_score - 0.8).abs() < 1e-9, "min_score applied");
    assert!(col.include_tests, "include_tests applied");
    assert_eq!(col.allow, vec!["custom_ok"], "allow applied");

    let pre = PreflightConfig::from_json_override(&json!({
        "max_results": 5,
        "observed_boundaries": false,
        "blast_radius": { "max_depth": 6 },
        "declared_boundaries": [
            { "from": "crates/core", "deny": ["crates/cli"], "reason": "core stays leaf" }
        ]
    }))
    .expect("valid preflight override");
    assert_eq!(pre.max_results, 5, "max_results applied");
    assert!(!pre.observed_boundaries, "observed_boundaries applied");
    assert_eq!(pre.blast_radius_max_depth, 6, "nested max_depth applied");
    assert_eq!(pre.declared_boundaries.len(), 1, "declared boundary parsed");

    assert!(
        CollisionConfig::from_json_override(&json!({"min_score": 1.5})).is_err(),
        "out of range min_score rejected"
    );
    assert!(
        PreflightConfig::from_json_override(&json!({"bad": true})).is_err(),
        "unknown preflight field rejected"
    );
}
