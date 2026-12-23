use std::collections::BTreeSet;

use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::plan::Severity;

use super::{
    RatchetStrictness, STALE_SUPPRESSION_RULE, SuppressionRatchetFile, apply_check_ratchet,
    count_live, prune_saved_counts,
};

fn sample_diag(path: &str, rule_id: &str, line: usize) -> Diagnostic {
    Diagnostic {
        rule_id: rule_id.to_owned(),
        path: path.to_owned(),
        span: Span {
            line,
            column: 1,
            end_line: line,
            end_column: 4,
            byte_start: 0,
            byte_end: 0,
        },
        severity: Severity::Error,
        message: "hit".to_owned(),
        note: None,
        fix: None,
    }
}

#[test]
fn ratchet_suppresses_fails_on_growth_flags_stale_and_prunes() {
    let two = vec![
        sample_diag("src/a.rs", "rust/unwrap", 1),
        sample_diag("src/a.rs", "rust/unwrap", 2),
    ];
    let saved = SuppressionRatchetFile {
        version: 1,
        counts: count_live(&two),
    };

    // 2 hits match saved cap cleanly.
    let at_cap = apply_check_ratchet(
        &saved,
        RatchetStrictness::Strict,
        &count_live(&two),
        two,
        None,
    );
    assert!(at_cap.is_empty(), "hits at saved cap must be suppressed");

    // 3 hits exceed cap of 2 -> 1 finding reported.
    let three = vec![
        sample_diag("src/a.rs", "rust/unwrap", 1),
        sample_diag("src/a.rs", "rust/unwrap", 2),
        sample_diag("src/a.rs", "rust/unwrap", 3),
    ];
    let grown = apply_check_ratchet(
        &saved,
        RatchetStrictness::Strict,
        &count_live(&three),
        three,
        None,
    );
    assert_eq!(grown.len(), 1, "extra hit above cap must report");

    // 1 hit below cap of 2 -> strict mode flags stale suppression.
    let one = vec![sample_diag("src/a.rs", "rust/unwrap", 1)];
    let live_one = count_live(&one);
    let stale = apply_check_ratchet(
        &saved,
        RatchetStrictness::Strict,
        &live_one,
        one.clone(),
        None,
    );
    assert_eq!(
        stale.first().map(|d| d.rule_id.as_str()),
        Some(STALE_SUPPRESSION_RULE),
        "strict mode must flag stale count"
    );

    // Partial scope excludes src/a.rs -> no false stale finding and prune
    // preserves entry.
    let other_scope = BTreeSet::from(["src/other.rs".to_owned()]);
    let scoped_check = apply_check_ratchet(
        &saved,
        RatchetStrictness::Strict,
        &count_live(&[]),
        Vec::new(),
        Some(&other_scope),
    );
    assert!(
        scoped_check.is_empty(),
        "unscanned files must not trigger stale warnings"
    );
    let scoped_prune = prune_saved_counts(&saved, &count_live(&[]), Some(&other_scope));
    assert_eq!(
        scoped_prune.counts, saved.counts,
        "scoped prune must preserve unscanned entries"
    );

    // Pruning shrinks saved count from 2 to 1 and clears stale warning.
    let pruned_file = prune_saved_counts(&saved, &live_one, None);
    assert_eq!(
        pruned_file
            .counts
            .get("src/a.rs")
            .and_then(|m| m.get("rust/unwrap"))
            .copied(),
        Some(1),
        "saved cap must shrink to 1"
    );
    let after_prune = apply_check_ratchet(
        &pruned_file,
        RatchetStrictness::Strict,
        &live_one,
        one,
        None,
    );
    assert!(after_prune.is_empty(), "prune clears stale warning");
}
