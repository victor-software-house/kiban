use kiban_core::error::KibanError;
use rstest::rstest;
use serde_json::{Value as JsonValue, json};

use super::{CollisionConfig, MapConfig, PreflightConfig, TokenCounterMode};

#[rstest]
#[case::chars_div_4("chars_div_4", TokenCounterMode::CharsDiv4)]
#[case::chars_alias("chars", TokenCounterMode::CharsDiv4)]
#[case::word_symbol("word_symbol", TokenCounterMode::WordSymbol)]
#[case::words_alias("words", TokenCounterMode::WordSymbol)]
fn token_counter_mode_parses_known_modes(#[case] raw: &str, #[case] expected: TokenCounterMode) {
    let parsed = TokenCounterMode::parse(raw).expect("known token mode");
    assert_eq!(parsed, expected, "parsed token counter mode");
}

#[test]
fn token_counter_mode_rejects_unknown_value() {
    let err = TokenCounterMode::parse("bpe").expect_err("unknown token mode must fail");
    let KibanError::InvalidSetting {
        name,
        given,
        expected,
    } = err
    else {
        panic!("expected InvalidSetting, got {err:?}");
    };
    assert_eq!(name, "map.token_mode", "setting name");
    assert_eq!(given, "bpe", "rejected value");
    assert_eq!(
        expected, r#""chars_div_4" or "word_symbol""#,
        "expected choices"
    );
}

#[test]
fn map_config_parses_valid_overrides() {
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
}

#[test]
fn map_config_rejects_non_object_override() {
    let err = MapConfig::from_json_override(&json!([])).expect_err("non-object map must fail");
    let KibanError::InvalidOption {
        section,
        key,
        reason,
    } = err
    else {
        panic!("expected InvalidOption, got {err:?}");
    };
    assert_eq!(section, "map", "section");
    assert_eq!(key, "config", "key");
    assert_eq!(reason, "must be a table/object", "reason");
}

#[rstest]
#[case::damping_non_num(r#"{"damping": "high"}"#)]
#[case::token_mode_non_str(r#"{"token_mode": 4}"#)]
#[case::token_mode_unknown(r#"{"token_mode": "bpe"}"#)]
#[case::hotspots_limit_neg(r#"{"hotspots_limit": -1}"#)]
#[case::weights_non_object(r#"{"weights": 1}"#)]
#[case::weights_non_num(r#"{"weights": {"focus": "big"}}"#)]
fn map_config_rejects_malformed_json_options(#[case] input: &str) {
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    let err = MapConfig::from_json_override(&val).expect_err("invalid map option must fail");
    let KibanError::Parse { format, detail } = err else {
        panic!("expected Parse, got {err:?}");
    };
    assert_eq!(format, "map override", "parse format");
    assert!(!detail.is_empty(), "parse detail");
}

#[rstest]
#[case::damping_one(
    r#"{"damping": 1.0}"#,
    "map.damping",
    "1",
    "must lie strictly between 0.0 and 1.0"
)]
#[case::damping_zero(
    r#"{"damping": 0.0}"#,
    "map.damping",
    "0",
    "must lie strictly between 0.0 and 1.0"
)]
#[case::epsilon_zero(r#"{"epsilon": 0.0}"#, "map.epsilon", "0", "must be positive")]
#[case::max_iters_zero(
    r#"{"max_iters": 0}"#,
    "map.max_iters",
    "0",
    "must be a positive integer"
)]
#[case::weight_negative(
    r#"{"weights": {"mentioned": -1.0}}"#,
    "map.weights.mentioned",
    "-1",
    "must be non-negative"
)]
fn map_config_rejects_out_of_range_bounds(
    #[case] input: &str,
    #[case] expected_name: &str,
    #[case] expected_actual: &str,
    #[case] expected_constraint: &str,
) {
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    let err = MapConfig::from_json_override(&val).expect_err("out of range map value must fail");
    let KibanError::OutOfRange {
        name,
        actual,
        constraint,
    } = err
    else {
        panic!("expected OutOfRange, got {err:?}");
    };
    assert_eq!(name, expected_name, "range name");
    assert_eq!(actual, expected_actual, "range actual");
    assert_eq!(constraint, expected_constraint, "range constraint");
}

#[rstest]
#[case::top_level(r#"{"unknown_key": 1}"#, "map", "unknown_key")]
#[case::weights(r#"{"weights": {"nope": 1.0}}"#, "map", "nope")]
fn map_config_rejects_unknown_options(
    #[case] input: &str,
    #[case] expected_section: &str,
    #[case] expected_key: &str,
) {
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    let err = MapConfig::from_json_override(&val).expect_err("unknown map option must fail");
    let KibanError::UnknownOption { section, key } = err else {
        panic!("expected UnknownOption, got {err:?}");
    };
    assert_eq!(section, expected_section, "section");
    assert_eq!(key, expected_key, "key");
}

#[test]
fn collision_and_preflight_configs_parse_valid_overrides() {
    let col = CollisionConfig::from_json_override(&json!({
        "min_score": 0.8,
        "strip_affixes": ["is_", "_helper"],
        "stopwords": ["new"],
        "include_tests": true,
        "allow": "custom_ok",
        "max_edits": 1,
        "min_stems": 2
    }))
    .expect("valid collision override");
    assert!((col.min_score - 0.8).abs() < 1e-9, "min_score applied");
    assert!(col.include_tests, "include_tests applied");
    assert_eq!(col.allow, vec!["custom_ok"], "single-string allow applied");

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

    let flat_depth = PreflightConfig::from_json_override(&json!({
        "blast_radius_max_depth": 3
    }))
    .expect("valid flat depth override");
    assert_eq!(
        flat_depth.blast_radius_max_depth, 3,
        "flat max_depth applied"
    );

    let flat_wins = PreflightConfig::from_json_override(&json!({
        "blast_radius": { "max_depth": 6 },
        "blast_radius_max_depth": 3
    }))
    .expect("flat key takes precedence over nested alias");
    assert_eq!(
        flat_wins.blast_radius_max_depth, 3,
        "flat blast_radius_max_depth must win over nested blast_radius.max_depth"
    );

    let nested_zero_err = PreflightConfig::from_json_override(&json!({
        "blast_radius": { "max_depth": 0 },
        "blast_radius_max_depth": 3
    }))
    .expect_err("zero nested max_depth must fail even when flat key is set");
    let KibanError::OutOfRange {
        name,
        actual,
        constraint,
    } = nested_zero_err
    else {
        panic!("expected OutOfRange, got {nested_zero_err:?}");
    };
    assert_eq!(
        name, "preflight.blast_radius.max_depth",
        "nested field name"
    );
    assert_eq!(actual, "0", "nested field actual");
    assert_eq!(
        constraint, "must be a positive integer",
        "nested field constraint"
    );
}

#[test]
fn collision_config_rejects_non_object_override() {
    let err =
        CollisionConfig::from_json_override(&json!(true)).expect_err("non-object collision option");
    let KibanError::InvalidOption {
        section,
        key,
        reason,
    } = err
    else {
        panic!("expected InvalidOption, got {err:?}");
    };
    assert_eq!(section, "collisions", "section");
    assert_eq!(key, "config", "key");
    assert_eq!(reason, "must be a table/object", "reason");
}

#[rstest]
#[case::include_tests_str(r#"{"include_tests": "yes"}"#)]
#[case::allow_number(r#"{"allow": 42}"#)]
#[case::allow_bad_entry(r#"{"allow": ["ok", 7]}"#)]
fn collision_config_rejects_malformed_json_options(#[case] input: &str) {
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    let err = CollisionConfig::from_json_override(&val).expect_err("invalid collision option");
    let KibanError::Parse { format, detail } = err else {
        panic!("expected Parse, got {err:?}");
    };
    assert_eq!(format, "collisions override", "parse format");
    assert!(!detail.is_empty(), "parse detail");
}

#[test]
fn collision_config_rejects_out_of_range_and_unknown_options() {
    let score_err = CollisionConfig::from_json_override(&json!({"min_score": 1.5}))
        .expect_err("out of range min_score rejected");
    let KibanError::OutOfRange {
        name,
        actual,
        constraint,
    } = score_err
    else {
        panic!("expected OutOfRange, got {score_err:?}");
    };
    assert_eq!(name, "collisions.min_score", "min_score field");
    assert_eq!(actual, "1.5", "min_score actual");
    assert_eq!(constraint, "must be in [0.0, 1.0]", "min_score constraint");

    let unk_err = CollisionConfig::from_json_override(&json!({"extra": 1}))
        .expect_err("unknown collision option rejected");
    let KibanError::UnknownOption { section, key } = unk_err else {
        panic!("expected UnknownOption, got {unk_err:?}");
    };
    assert_eq!(section, "collisions", "section");
    assert_eq!(key, "extra", "key");
}

#[rstest]
#[case::non_object("123", "preflight", "config", "must be a table/object")]
#[case::blast_radius_non_obj(
    r#"{"blast_radius": 3}"#,
    "preflight",
    "blast_radius",
    "must be a table/object"
)]
fn preflight_config_rejects_non_object_options(
    #[case] input: &str,
    #[case] expected_section: &str,
    #[case] expected_key: &str,
    #[case] expected_reason: &str,
) {
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    let err = PreflightConfig::from_json_override(&val).expect_err("invalid preflight option");
    let KibanError::InvalidOption {
        section,
        key,
        reason,
    } = err
    else {
        panic!("expected InvalidOption, got {err:?}");
    };
    assert_eq!(section, expected_section, "section");
    assert_eq!(key, expected_key, "key");
    assert_eq!(reason, expected_reason, "reason");
}

#[rstest]
#[case::boundaries_non_list(r#"{"declared_boundaries": {}}"#)]
#[case::boundaries_non_obj_entry(r#"{"declared_boundaries": ["bad"]}"#)]
#[case::boundaries_missing_from(r#"{"declared_boundaries": [{"deny": ["a"]}]}"#)]
#[case::boundaries_missing_deny(r#"{"declared_boundaries": [{"from": "a"}]}"#)]
fn preflight_config_rejects_malformed_json_options(#[case] input: &str) {
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    let err = PreflightConfig::from_json_override(&val).expect_err("invalid preflight option");
    let KibanError::Parse { format, detail } = err else {
        panic!("expected Parse, got {err:?}");
    };
    assert_eq!(format, "preflight override", "parse format");
    assert!(!detail.is_empty(), "parse detail");
}

#[rstest]
#[case::top_level(r#"{"bad": true}"#, "preflight", "bad")]
#[case::nested_blast_radius(r#"{"blast_radius": {"other": 2}}"#, "preflight.blast_radius", "other")]
fn preflight_config_rejects_unknown_options(
    #[case] input: &str,
    #[case] expected_section: &str,
    #[case] expected_key: &str,
) {
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    let err = PreflightConfig::from_json_override(&val).expect_err("unknown preflight option");
    let KibanError::UnknownOption { section, key } = err else {
        panic!("expected UnknownOption, got {err:?}");
    };
    assert_eq!(section, expected_section, "section");
    assert_eq!(key, expected_key, "key");
}
