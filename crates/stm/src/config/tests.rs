use kiban_core::{error::KibanError, plan::DEFAULT_FIX_MIN_CONFIDENCE};
use kiban_syntax::lang::Language;
use rstest::rstest;
use serde_json::{Value as JsonValue, json};

use super::{StmConfig, VariadicBounds};

#[test]
fn stm_config_parses_overrides_and_per_lang_sigils() {
    let bounds = VariadicBounds::default();
    assert_eq!(bounds.min_occurs, 0, "default min_occurs");
    assert_eq!(bounds.max_occurs, None, "default max_occurs");
    assert!(bounds.greedy, "default greedy");
    assert_eq!(
        StmConfig::default().min_confidence.to_bits(),
        DEFAULT_FIX_MIN_CONFIDENCE.to_bits(),
        "default min_confidence matches core constant"
    );

    let cfg = StmConfig::from_json_override(&json!({
        "single_sigil": "$",
        "variadic_sigil": "$$$",
        "max_backtrack_steps": 128,
        "default_greedy": false,
        "auto_parenthesize": false,
        "luau_predicate_timeout_ms": 25,
        "min_confidence": 0.9,
        "per_lang_sigils": {
            "bash": { "single": "@", "variadic": "@@@" }
        }
    }))
    .expect("valid stm override");

    assert_eq!(cfg.max_backtrack_steps, 128, "backtrack cap applied");
    assert!(!cfg.default_greedy, "default_greedy applied");
    assert!(!cfg.auto_parenthesize, "auto_parenthesize applied");
    assert_eq!(cfg.luau_predicate_timeout_ms, 25, "timeout applied");
    assert!(
        (cfg.min_confidence - 0.9).abs() < 1e-4,
        "confidence applied"
    );
    assert_eq!(
        cfg.sigils_for(Language::Bash),
        ("@", "@@@"),
        "bash sigil override resolves"
    );
    assert_eq!(
        cfg.sigils_for(Language::Rust),
        ("$", "$$$"),
        "default sigils apply to other languages"
    );
}

#[rstest]
#[case::non_object("42", "stm", "override", "must be a table/object")]
#[case::empty_single_sigil(
    r#"{"single_sigil": ""}"#,
    "stm",
    "single_sigil",
    "must be a non-empty string"
)]
#[case::zero_backtrack(
    r#"{"max_backtrack_steps": 0}"#,
    "stm",
    "max_backtrack_steps",
    "must be a positive integer"
)]
#[case::zero_timeout(
    r#"{"luau_predicate_timeout_ms": 0}"#,
    "stm",
    "luau_predicate_timeout_ms",
    "must be a positive integer"
)]
#[case::per_lang_non_object(
    r#"{"per_lang_sigils": []}"#,
    "stm",
    "per_lang_sigils",
    "must be a map from language key to { single, variadic }"
)]
#[case::per_lang_empty_single(
    r#"{"per_lang_sigils": {"rust": {"single": "", "variadic": "@@@"}}}"#,
    "stm.per_lang_sigils",
    "single",
    "must be a non-empty string"
)]
#[case::per_lang_empty_variadic(
    r#"{"per_lang_sigils": {"rust": {"single": "@", "variadic": ""}}}"#,
    "stm.per_lang_sigils",
    "variadic",
    "must be a non-empty string"
)]
fn stm_config_rejects_invalid_options(
    #[case] input: &str,
    #[case] expected_section: &str,
    #[case] expected_key: &str,
    #[case] expected_reason: &str,
) {
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    let err = StmConfig::from_json_override(&val).expect_err("invalid stm option must fail");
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
#[case::non_string_variadic_sigil(r#"{"variadic_sigil": 99}"#, "stm override")]
#[case::non_bool_greedy(r#"{"default_greedy": "no"}"#, "stm override")]
#[case::non_bool_parens(r#"{"auto_parenthesize": 1}"#, "stm override")]
#[case::non_num_confidence(r#"{"min_confidence": "high"}"#, "stm override")]
#[case::per_lang_entry_non_object(
    r#"{"per_lang_sigils": {"rust": "bad"}}"#,
    "stm.per_lang_sigils override"
)]
#[case::per_lang_missing_single(
    r#"{"per_lang_sigils": {"rust": {"variadic": "@@@"}}}"#,
    "stm.per_lang_sigils override"
)]
#[case::per_lang_missing_variadic(
    r#"{"per_lang_sigils": {"rust": {"single": "@"}}}"#,
    "stm.per_lang_sigils override"
)]
fn stm_config_rejects_malformed_json_options(#[case] input: &str, #[case] expected_format: &str) {
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    let err = StmConfig::from_json_override(&val).expect_err("malformed stm option must fail");
    let KibanError::Parse { format, detail } = err else {
        panic!("expected Parse, got {err:?}");
    };
    assert_eq!(format, expected_format, "parse format");
    assert!(!detail.is_empty(), "parse detail");
}

#[rstest]
#[case::confidence_above_one(r#"{"min_confidence": 1.5}"#, "1.5")]
#[case::confidence_negative(r#"{"min_confidence": -0.25}"#, "-0.25")]
fn stm_config_rejects_out_of_range_confidence(#[case] input: &str, #[case] expected_actual: &str) {
    let val: JsonValue = serde_json::from_str(input).expect("valid test json");
    let err = StmConfig::from_json_override(&val).expect_err("out of range confidence must fail");
    let KibanError::OutOfRange {
        name,
        actual,
        constraint,
    } = err
    else {
        panic!("expected OutOfRange, got {err:?}");
    };
    assert_eq!(name, "stm.min_confidence", "range name");
    assert_eq!(actual, expected_actual, "range actual");
    assert_eq!(constraint, "must lie in [0.0, 1.0]", "range constraint");
}

#[test]
fn stm_config_rejects_unknown_field_and_unknown_language() {
    let unknown_opt = StmConfig::from_json_override(&json!({"unknown_field": true}))
        .expect_err("unknown field rejected");
    let KibanError::UnknownOption { section, key } = unknown_opt else {
        panic!("expected UnknownOption, got {unknown_opt:?}");
    };
    assert_eq!(section, "stm", "unknown section");
    assert_eq!(key, "unknown_field", "unknown key");

    let unknown_lang = StmConfig::from_json_override(&json!({
        "per_lang_sigils": { "cobol": { "single": "@", "variadic": "@@@" } }
    }))
    .expect_err("unknown language rejected");
    let KibanError::UnknownReference { category, name } = unknown_lang else {
        panic!("expected UnknownReference, got {unknown_lang:?}");
    };
    assert_eq!(category, "language", "reference category");
    assert_eq!(name, "cobol", "reference name");
}
