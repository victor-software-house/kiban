use kiban_core::{error::KibanError, plan::Severity};
use rstest::rstest;
use serde_json::{Value as JsonValue, json};

use super::{DuplicateConfig, DuplicateOptions, IdentifierMode, LiteralMode, TestScope};

#[test]
fn from_options_applies_modes_and_clamps_pair_defaults() {
    let exact = DuplicateConfig::from_options(DuplicateOptions {
        warn_tokens: Some(80),
        error_tokens: None,
        warn_lines: None,
        error_lines: Some(3),
        warn_occurrences: Some(3),
        error_occurrences: Some(4),
        normalize_identifiers: Some(false),
        normalize_literals: Some(false),
        ignore_tests: Some(false),
        exclude: vec!["**/gen/**".to_owned()],
    })
    .expect("valid duplicate options");

    assert_eq!(exact.warn_tokens, 80, "warn_tokens preserved");
    assert_eq!(
        exact.error_tokens, 80,
        "error_tokens raised to match warn_tokens"
    );
    assert_eq!(
        exact.warn_lines, 3,
        "warn_lines lowered to match error_lines"
    );
    assert_eq!(exact.error_lines, 3, "error_lines preserved");
    assert_eq!(exact.warn_occurrences, 3, "warn_occurrences preserved");
    assert_eq!(exact.error_occurrences, 4, "error_occurrences preserved");
    assert_eq!(
        exact.identifier_mode,
        IdentifierMode::Exact,
        "normalize_identifiers = false selects Exact"
    );
    assert_eq!(
        exact.literal_mode,
        LiteralMode::Exact,
        "normalize_literals = false selects Exact"
    );
    assert_eq!(
        exact.test_scope,
        TestScope::IncludeTests,
        "ignore_tests = false selects IncludeTests"
    );
    assert_eq!(exact.exclude, vec!["**/gen/**"], "exclude preserved");

    let defaults = DuplicateConfig::from_options(DuplicateOptions {
        normalize_identifiers: Some(true),
        normalize_literals: Some(true),
        ignore_tests: Some(true),
        ..DuplicateOptions::default()
    })
    .expect("true option switches");
    assert_eq!(
        defaults.identifier_mode,
        IdentifierMode::AlphaRename,
        "normalize_identifiers = true selects AlphaRename"
    );
    assert_eq!(
        defaults.literal_mode,
        LiteralMode::Normalize,
        "normalize_literals = true selects Normalize"
    );
    assert_eq!(
        defaults.test_scope,
        TestScope::SkipTests,
        "ignore_tests = true selects SkipTests"
    );
}

#[test]
fn from_json_override_parses_core_spaces_and_noise_sections() {
    let cfg = DuplicateConfig::from_json_override(&json!({
        "warn_tokens": 12,
        "error_tokens": 30,
        "warn_lines": 4,
        "error_lines": 8,
        "warn_occurrences": 2,
        "error_occurrences": 5,
        "normalize_identifiers": false,
        "normalize_literals": false,
        "ignore_tests": false,
        "exclude": ["target/**"],
        "preserve_callees": false,
        "spaces": {
            "value": false,
            "member": false,
            "label": false,
            "type": false,
            "self": false
        },
        "commutative_ops": ["+", "*"],
        "relational_mirrors": [["<", ">"]],
        "noise_guards": {
            "zero_weight_delimiters": false,
            "skip_class_member_windows": false,
            "skip_swift_stored_props": false,
            "skip_swift_interfaces": false,
            "skip_constructors": true,
            "skip_docstrings": false
        }
    }))
    .expect("valid core duplicates json override");

    assert_eq!(cfg.warn_tokens, 12, "warn_tokens");
    assert_eq!(cfg.error_tokens, 30, "error_tokens");
    assert_eq!(cfg.warn_lines, 4, "warn_lines");
    assert_eq!(cfg.error_lines, 8, "error_lines");
    assert_eq!(cfg.warn_occurrences, 2, "warn_occurrences");
    assert_eq!(cfg.error_occurrences, 5, "error_occurrences");
    assert!(!cfg.preserve_callees, "preserve_callees");
    assert!(!cfg.spaces.locals, "spaces.locals via value alias");
    assert!(!cfg.spaces.member, "spaces.member");
    assert!(!cfg.spaces.label, "spaces.label");
    assert!(!cfg.spaces.type_names, "spaces.type_names via type alias");
    assert!(!cfg.spaces.self_name, "spaces.self_name via self alias");
    assert_eq!(cfg.commutative_ops, vec!["+", "*"], "commutative_ops");
    assert_eq!(
        cfg.relational_mirrors,
        vec![("<".to_owned(), ">".to_owned())],
        "relational_mirrors"
    );
    assert!(
        cfg.noise_guards.skip_constructors,
        "noise_guards.skip_constructors"
    );
    assert!(
        !cfg.noise_guards.skip_docstrings,
        "noise_guards.skip_docstrings"
    );
}

#[test]
fn from_json_override_parses_tier3_canonical_weights_and_clamps_minimums() {
    let cfg = DuplicateConfig::from_json_override(&json!({
        "max_gap_stmts": 4,
        "max_gap_lines": 10,
        "min_gap_similarity": 0.8,
        "tier3_enabled": false,
        "tier3_severity": "error",
        "tier3_min_sim": 0.9,
        "uncertain_band": [0.5, 0.75],
        "rnr_min": 0.25,
        "boilerplate_z_max": 3.5,
        "max_bucket_size": 0,
        "max_unit_tokens": 0,
        "canonical_weights": {
            "exported": 4.0,
            "shared_module": 2.5,
            "fan_in": 1.0,
            "shared_paths": ["pkg"]
        }
    }))
    .expect("valid tier3 duplicates json override");

    assert_eq!(cfg.max_gap_stmts, 4, "max_gap_stmts");
    assert_eq!(cfg.max_gap_lines, 10, "max_gap_lines");
    assert_eq!(
        cfg.min_gap_similarity.to_bits(),
        0.8_f64.to_bits(),
        "min_gap_similarity"
    );
    assert!(!cfg.tier3_enabled, "tier3_enabled");
    assert_eq!(cfg.tier3_severity, Some(Severity::Error), "tier3_severity");
    assert_eq!(
        cfg.tier3_min_sim.to_bits(),
        0.9_f64.to_bits(),
        "tier3_min_sim"
    );
    assert_eq!(
        cfg.uncertain_band.0.to_bits(),
        0.5_f64.to_bits(),
        "uncertain_band low"
    );
    assert_eq!(
        cfg.uncertain_band.1.to_bits(),
        0.75_f64.to_bits(),
        "uncertain_band high"
    );
    assert_eq!(cfg.rnr_min.to_bits(), 0.25_f64.to_bits(), "rnr_min");
    assert_eq!(
        cfg.boilerplate_z_max.to_bits(),
        3.5_f64.to_bits(),
        "boilerplate_z_max"
    );
    assert_eq!(cfg.max_bucket_size, 1, "max_bucket_size clamped to 1");
    assert_eq!(cfg.max_unit_tokens, 1, "max_unit_tokens clamped to 1");
    assert_eq!(
        cfg.canonical_weights.exported.to_bits(),
        4.0_f64.to_bits(),
        "canonical exported"
    );
    assert_eq!(
        cfg.canonical_weights.shared_paths,
        vec!["pkg"],
        "canonical shared_paths"
    );
}

#[rstest]
#[case::non_object("42", "duplicates", "config", "must be a table")]
#[case::warn_tokens_type(
    r#"{"warn_tokens": -1}"#,
    "duplicates",
    "warn_tokens",
    "must be a non-negative integer"
)]
#[case::preserve_callees_type(
    r#"{"preserve_callees": "yes"}"#,
    "duplicates",
    "preserve_callees",
    "must be a boolean"
)]
#[case::spaces_non_object(r#"{"spaces": []}"#, "duplicates", "spaces", "must be a table")]
#[case::spaces_bad_bool(
    r#"{"spaces": {"locals": 1}}"#,
    "duplicates",
    "locals",
    "must be a boolean"
)]
#[case::noise_non_object(
    r#"{"noise_guards": "off"}"#,
    "duplicates",
    "noise_guards",
    "must be a table"
)]
#[case::noise_bad_bool(
    r#"{"noise_guards": {"skip_docstrings": 0}}"#,
    "duplicates",
    "skip_docstrings",
    "must be a boolean"
)]
#[case::canonical_non_object(
    r#"{"canonical_weights": 1}"#,
    "duplicates",
    "canonical_weights",
    "must be a table"
)]
#[case::canonical_neg_weight(
    r#"{"canonical_weights": {"exported": -1.0}}"#,
    "duplicates",
    "exported",
    "must be a non-negative number"
)]
#[case::canonical_bad_paths(
    r#"{"canonical_weights": {"shared_paths": "core"}}"#,
    "duplicates",
    "shared_paths",
    "must be a list of strings"
)]
#[case::exclude_non_list(
    r#"{"exclude": "target/**"}"#,
    "duplicates",
    "exclude",
    "must be a list of strings"
)]
#[case::exclude_non_string_entry(
    r#"{"exclude": ["ok", 42]}"#,
    "duplicates",
    "exclude",
    "entries must be strings"
)]
#[case::mirrors_non_list(
    r#"{"relational_mirrors": "<"}"#,
    "duplicates",
    "relational_mirrors",
    "must be a list of two-string pairs"
)]
#[case::mirrors_bad_entry(
    r#"{"relational_mirrors": [["<"]]}"#,
    "duplicates",
    "relational_mirrors",
    "entries must be two-string pairs"
)]
#[case::min_gap_sim_high(
    r#"{"min_gap_similarity": 1.2}"#,
    "duplicates",
    "min_gap_similarity",
    "must be a number in 0.0..=1.0"
)]
#[case::tier3_min_sim_neg(
    r#"{"tier3_min_sim": -0.1}"#,
    "duplicates",
    "tier3_min_sim",
    "must be a number in 0.0..=1.0"
)]
#[case::tier3_severity_non_str(
    r#"{"tier3_severity": 1}"#,
    "duplicates",
    "tier3_severity",
    "must be a string"
)]
#[case::uncertain_band_not_pair(
    r#"{"uncertain_band": [0.5]}"#,
    "duplicates",
    "uncertain_band",
    "must be a [low, high] pair"
)]
#[case::uncertain_band_inverted(
    r#"{"uncertain_band": [0.9, 0.4]}"#,
    "duplicates",
    "uncertain_band",
    "must satisfy 0.0 <= low <= high <= 1.0"
)]
#[case::uncertain_band_out_of_unit(
    r#"{"uncertain_band": [-0.1, 0.5]}"#,
    "duplicates",
    "uncertain_band",
    "must satisfy 0.0 <= low <= high <= 1.0"
)]
#[case::boilerplate_z_neg(
    r#"{"boilerplate_z_max": -2.0}"#,
    "duplicates",
    "boilerplate_z_max",
    "must be a non-negative number"
)]
fn from_json_override_rejects_invalid_options(
    #[case] input: &str,
    #[case] expected_section: &str,
    #[case] expected_key: &str,
    #[case] expected_reason: &str,
) {
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    let err = DuplicateConfig::from_json_override(&val).expect_err("invalid option must fail");
    let KibanError::InvalidOption {
        section,
        key,
        reason,
    } = err
    else {
        panic!("expected InvalidOption, got {err:?}");
    };
    assert_eq!(section, expected_section, "error section");
    assert_eq!(key, expected_key, "error key");
    assert_eq!(reason, expected_reason, "error reason");
}

#[rstest]
#[case::top_level(r#"{"bogus": true}"#, "duplicates", "bogus")]
#[case::spaces(r#"{"spaces": {"bogus": true}}"#, "duplicates.spaces", "bogus")]
#[case::noise_guards(
    r#"{"noise_guards": {"bogus": true}}"#,
    "duplicates.noise_guards",
    "bogus"
)]
#[case::canonical_weights(
    r#"{"canonical_weights": {"bogus": 1.0}}"#,
    "duplicates.canonical_weights",
    "bogus"
)]
fn from_json_override_rejects_unknown_options(
    #[case] input: &str,
    #[case] expected_section: &str,
    #[case] expected_key: &str,
) {
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    let err = DuplicateConfig::from_json_override(&val).expect_err("unknown option must fail");
    let KibanError::UnknownOption { section, key } = err else {
        panic!("expected UnknownOption, got {err:?}");
    };
    assert_eq!(section, expected_section, "unknown option section");
    assert_eq!(key, expected_key, "unknown option key");
}

#[rstest]
#[case::warn_tokens_zero(
    r#"{"warn_tokens": 0}"#,
    "duplicates.warn_tokens",
    "0",
    "must be at least 1"
)]
#[case::error_lines_zero(
    r#"{"error_lines": 0}"#,
    "duplicates.error_lines",
    "0",
    "must be at least 1"
)]
#[case::warn_occurrences_one(
    r#"{"warn_occurrences": 1}"#,
    "duplicates.warn_occurrences",
    "1",
    "must be at least 2"
)]
#[case::error_below_warn(
    r#"{"warn_tokens": 40, "error_tokens": 20}"#,
    "duplicates.error_tokens",
    "20",
    "must be at least warn_tokens (40)"
)]
fn from_json_override_rejects_out_of_range_pairs(
    #[case] input: &str,
    #[case] expected_name: &str,
    #[case] expected_actual: &str,
    #[case] expected_constraint: &str,
) {
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    let err = DuplicateConfig::from_json_override(&val).expect_err("out of range must fail");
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

#[test]
fn from_json_override_rejects_unknown_tier3_severity() {
    let err = DuplicateConfig::from_json_override(&json!({"tier3_severity": "critical"}))
        .expect_err("invalid severity must fail");
    let KibanError::InvalidSetting {
        name,
        given,
        expected,
    } = err
    else {
        panic!("expected InvalidSetting, got {err:?}");
    };
    assert_eq!(name, "severity", "setting name");
    assert_eq!(given, "critical", "setting given");
    assert_eq!(expected, r#""error", "warn", or "off""#, "setting expected");
}
