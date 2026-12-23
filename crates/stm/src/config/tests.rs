use kiban_syntax::lang::Language;
use serde_json::json;

use super::StmConfig;

#[test]
fn stm_config_parses_overrides_and_per_lang_sigils() {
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

    assert!(
        StmConfig::from_json_override(&json!({"unknown_field": true})).is_err(),
        "unknown field rejected"
    );
    assert!(
        StmConfig::from_json_override(&json!({"min_confidence": 1.5})).is_err(),
        "confidence > 1.0 rejected"
    );
}
