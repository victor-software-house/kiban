use std::path::Path;

use kiban_core::plan::Severity;

use super::{contains_subslice, evaluate_containment, normalized_tokens, token_multiset_jaccard};
use crate::config::{ContainmentConfig, ContainmentRule, RuleMeta};

#[test]
fn renamed_local_copy_matches_normalized_token_and_jaccard_checks() {
    let protected = "pub fn verify_token(tok: &str, key: &str) -> bool { if tok.is_empty() { return false; } tok.len() == key.len() }";
    let copied = "pub fn check_secret(raw: &str, secret: &str) -> bool { if raw.is_empty() { return false; } raw.len() == secret.len() }";

    let t1 = normalized_tokens(protected);
    let t2 = normalized_tokens(copied);
    assert!(
        contains_subslice(&t2, &t1),
        "renamed locals normalize identically for Tier 1 containment"
    );
    let sim = token_multiset_jaccard(&t1, &t2);
    assert!(sim >= 0.99, "Jaccard similarity is ~1.0, got {sim}");
}

#[test]
fn missing_target_emits_idle_diagnostic_respecting_per_rule_override() {
    let cfg = ContainmentConfig {
        on_idle: Severity::Warn,
        rules: vec![
            ContainmentRule {
                meta: RuleMeta::builder()
                    .name("strict-missing")
                    .because("Keep token checks in crates/auth.")
                    .build(),
                code: "crates/auth/src/verify.rs#verify_token".to_owned(),
                not_in: vec!["crates/public/**".to_owned()],
                allow: Vec::new(),
                tiers: vec![1, 2, 3],
                min_similarity: 0.75,
                on_idle: Some(Severity::Error),
            },
            ContainmentRule {
                meta: RuleMeta::builder().name("ignored-missing").build(),
                code: "crates/auth/src/missing.rs#missing_fn".to_owned(),
                not_in: vec!["crates/public/**".to_owned()],
                allow: Vec::new(),
                tiers: vec![1, 2],
                min_similarity: 0.90,
                on_idle: Some(Severity::Off),
            },
        ],
    };

    let diags = evaluate_containment(Path::new("/nonexistent"), &[], &cfg);
    assert_eq!(diags.len(), 1, "only strict-missing reports idle error");
    let first = diags.first().expect("idle diagnostic");
    assert_eq!(first.rule_id, "arch/containment-idle");
    assert_eq!(first.severity, Severity::Error);
}
