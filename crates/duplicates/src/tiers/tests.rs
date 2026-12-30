use std::{collections::BTreeMap, slice};

use kiban_core::{cache::DuplicateFragment, diagnostic::Span};
use rstest::rstest;

use super::{
    CloneOccurrence, TriageVerdict, ceil_mul, classify_triage, detect_tier2_gapped,
    detect_tier3_near_miss, is_boilerplate_unit, rank_canonical_copy,
};
use crate::config::{CanonicalWeights, DuplicateConfig};

fn fake_span(start: usize, lines: usize) -> Span {
    Span {
        line: start,
        column: 1,
        end_line: start + lines,
        end_column: 1,
        byte_start: start * 40,
        byte_end: (start + lines) * 40,
    }
}

#[test]
fn tier2_bridges_single_inserted_statement_gap() {
    let f1 = DuplicateFragment {
        language: "rust".to_owned(),
        digest: "aaaa1111aaaa1111aaaa1111aaaa1111".to_owned(),
        span: fake_span(1, 8),
        tokens: 45,
        lines: 8,
        tier: 1,
        scope: Some("run_a".to_owned()),
        is_exported: true,
        ast_shape: 7,
        subtree_hashes: Vec::new(),
        stmt_hashes: vec![10, 20, 30, 40, 50],
        stmt_weights: Vec::new(),
    };
    let f2 = DuplicateFragment {
        language: "rust".to_owned(),
        digest: "bbbb2222bbbb2222bbbb2222bbbb2222".to_owned(),
        span: fake_span(20, 9),
        tokens: 48,
        lines: 9,
        tier: 1,
        scope: Some("run_b".to_owned()),
        is_exported: false,
        ast_shape: 7,
        subtree_hashes: Vec::new(),
        stmt_hashes: vec![10, 20, 999, 30, 40, 50],
        stmt_weights: Vec::new(),
    };
    let cfg = DuplicateConfig::default();
    let files = [
        ("crates/core/src/a.rs", &[f1][..]),
        ("crates/app/src/b.rs", &[f2][..]),
    ];
    let groups = detect_tier2_gapped(&files, &cfg, &BTreeMap::new());
    assert_eq!(
        groups.len(),
        1,
        "one inserted statement must form Tier-2 clone"
    );
    assert_eq!(groups[0].identity.tier, 2);
}

#[rstest]
#[case::interior_one_stmt_gap(
    vec![10, 20, 30, 40, 50],
    vec![10, 10, 10, 10, 10],
    vec![10, 20, 999, 30, 40, 50],
    vec![10, 10, 8, 10, 10, 10],
    1
)]
#[case::interior_two_stmt_gap(
    vec![10, 20, 30, 40, 50, 60],
    vec![10, 10, 10, 10, 10, 10],
    vec![10, 20, 991, 992, 30, 40, 50, 60],
    vec![10, 10, 7, 7, 10, 10, 10, 10],
    1
)]
#[case::trailing_divergent_large_fn_rejected(
    vec![10, 20, 30, 901],
    vec![9, 9, 9, 70],
    vec![10, 20, 30, 902],
    vec![9, 9, 9, 70],
    0
)]
#[case::leading_divergent_large_fn_rejected(
    vec![901, 10, 20, 30],
    vec![70, 9, 9, 9],
    vec![902, 10, 20, 30],
    vec![70, 9, 9, 9],
    0
)]
#[case::interior_divergent_large_fn_rejected(
    vec![10, 901, 20, 30],
    vec![9, 70, 9, 9],
    vec![10, 902, 20, 30],
    vec![9, 70, 9, 9],
    0
)]
fn tier2_gapped_alignment_enforces_interior_bounds_and_token_weight(
    #[case] hashes_a: Vec<u64>,
    #[case] weights_a: Vec<usize>,
    #[case] hashes_b: Vec<u64>,
    #[case] weights_b: Vec<usize>,
    #[case] expected_groups: usize,
) {
    let tokens_a: usize = weights_a.iter().sum();
    let tokens_b: usize = weights_b.iter().sum();
    let f1 = DuplicateFragment {
        language: "rust".to_owned(),
        digest: "1111aaaa1111aaaa1111aaaa1111aaaa".to_owned(),
        span: fake_span(1, 10),
        tokens: tokens_a,
        lines: 10,
        tier: 1,
        scope: Some("fn_a".to_owned()),
        is_exported: false,
        ast_shape: 7,
        subtree_hashes: Vec::new(),
        stmt_hashes: hashes_a,
        stmt_weights: weights_a,
    };
    let f2 = DuplicateFragment {
        language: "rust".to_owned(),
        digest: "2222bbbb2222bbbb2222bbbb2222bbbb".to_owned(),
        span: fake_span(30, 11),
        tokens: tokens_b,
        lines: 11,
        tier: 1,
        scope: Some("fn_b".to_owned()),
        is_exported: false,
        ast_shape: 7,
        subtree_hashes: Vec::new(),
        stmt_hashes: hashes_b,
        stmt_weights: weights_b,
    };
    let cfg = DuplicateConfig::default();
    let files = [
        ("crates/a/src/lib.rs", slice::from_ref(&f1)),
        ("crates/b/src/lib.rs", slice::from_ref(&f2)),
    ];
    let groups = detect_tier2_gapped(&files, &cfg, &BTreeMap::new());
    assert_eq!(groups.len(), expected_groups, "Tier-2 group count mismatch");
}

#[test]
fn tier3_matches_reordered_units_prunes_boilerplate_and_ranks_canonical() {
    let cfg = DuplicateConfig::default();
    assert_eq!(
        classify_triage(0.90, cfg.uncertain_band),
        TriageVerdict::Clone
    );
    assert_eq!(
        classify_triage(0.75, cfg.uncertain_band),
        TriageVerdict::Uncertain
    );
    assert_eq!(
        classify_triage(0.50, cfg.uncertain_band),
        TriageVerdict::NonClone
    );

    let repeated = vec![7u64; 30];
    assert!(
        is_boilerplate_unit(&repeated, &cfg),
        "low repeat ratio must be rejected as boilerplate"
    );

    let f1 = DuplicateFragment {
        language: "rust".to_owned(),
        digest: "cccc1111cccc1111cccc1111cccc1111".to_owned(),
        span: fake_span(1, 10),
        tokens: 55,
        lines: 10,
        tier: 1,
        scope: Some("shared_parse".to_owned()),
        is_exported: true,
        ast_shape: 42,
        subtree_hashes: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
        stmt_hashes: Vec::new(),
        stmt_weights: Vec::new(),
    };
    let f2 = DuplicateFragment {
        language: "rust".to_owned(),
        digest: "dddd2222dddd2222dddd2222dddd2222".to_owned(),
        span: fake_span(1, 10),
        tokens: 55,
        lines: 10,
        tier: 1,
        scope: Some("local_parse".to_owned()),
        is_exported: false,
        ast_shape: 42,
        subtree_hashes: vec![10, 9, 8, 7, 6, 5, 4, 3, 2, 99],
        stmt_hashes: Vec::new(),
        stmt_weights: Vec::new(),
    };

    let files = [
        ("crates/leaf/src/local.rs", slice::from_ref(&f2)),
        ("crates/core/src/shared.rs", slice::from_ref(&f1)),
    ];
    let groups = detect_tier3_near_miss(&files, &cfg, &BTreeMap::new());
    assert_eq!(
        groups.len(),
        1,
        "reordered multiset above tier3_min_sim must match"
    );
    assert_eq!(groups[0].identity.tier, 3);

    let mut fan_in = BTreeMap::new();
    fan_in.insert("shared_parse".to_owned(), 12usize);
    fan_in.insert("local_parse".to_owned(), 1usize);
    let occs = [
        CloneOccurrence {
            path: "crates/leaf/src/local.rs",
            fragment: &f2,
        },
        CloneOccurrence {
            path: "crates/core/src/shared.rs",
            fragment: &f1,
        },
    ];
    let best = rank_canonical_copy(&occs, &CanonicalWeights::default(), &fan_in);
    assert_eq!(
        best, 1,
        "exported shared core copy with high fan-in must win"
    );
}

#[rstest]
#[case::matching_shape_accepts_uncertain_band(10, 10, 50, 52, 42, 42, 1)]
#[case::mismatched_lines_rejects_uncertain_band(10, 30, 50, 52, 42, 42, 0)]
fn tier3_uncertain_band_applies_ast_feature_verification(
    #[case] lines_a: usize,
    #[case] lines_b: usize,
    #[case] tokens_a: usize,
    #[case] tokens_b: usize,
    #[case] shape_a: u64,
    #[case] shape_b: u64,
    #[case] expected_groups: usize,
) {
    let f1 = DuplicateFragment {
        language: "rust".to_owned(),
        digest: "eeee1111eeee1111eeee1111eeee1111".to_owned(),
        span: fake_span(1, lines_a),
        tokens: tokens_a,
        lines: lines_a,
        tier: 1,
        scope: Some("batch_a".to_owned()),
        is_exported: false,
        ast_shape: shape_a,
        subtree_hashes: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
        stmt_hashes: Vec::new(),
        stmt_weights: Vec::new(),
    };
    let f2 = DuplicateFragment {
        language: "rust".to_owned(),
        digest: "ffff2222ffff2222ffff2222ffff2222".to_owned(),
        span: fake_span(1, lines_b),
        tokens: tokens_b,
        lines: lines_b,
        tier: 1,
        scope: Some("batch_b".to_owned()),
        is_exported: false,
        ast_shape: shape_b,
        // 7/10 = 0.70 sits in uncertain_band [0.65, 0.75).
        subtree_hashes: vec![1, 2, 3, 4, 5, 6, 7, 91, 92, 93],
        stmt_hashes: Vec::new(),
        stmt_weights: Vec::new(),
    };
    let cfg = DuplicateConfig::default();
    let files = [
        ("crates/a/src/lib.rs", slice::from_ref(&f1)),
        ("crates/b/src/lib.rs", slice::from_ref(&f2)),
    ];
    let groups = detect_tier3_near_miss(&files, &cfg, &BTreeMap::new());
    assert_eq!(
        groups.len(),
        expected_groups,
        "uncertain band verification mismatch"
    );
}

#[test]
fn overlapping_same_file_spans_collapse_in_tier2_and_tier3_clusters() {
    let make_frag = |digest: &str, start: usize, end: usize, lines: usize| DuplicateFragment {
        language: "rust".to_owned(),
        digest: digest.to_owned(),
        span: Span {
            line: start,
            column: 1,
            end_line: end,
            end_column: 1,
            byte_start: start * 40,
            byte_end: end * 40,
        },
        tokens: 55,
        lines,
        tier: 1,
        scope: Some("helper".to_owned()),
        is_exported: false,
        ast_shape: 7,
        subtree_hashes: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
        stmt_hashes: vec![10, 20, 30, 40, 50],
        stmt_weights: Vec::new(),
    };

    // File A has three nested spans that link through File B.
    let a_outer = make_frag("aaaa1111aaaa1111aaaa1111aaaa1111", 1, 12, 11);
    let a_mid = make_frag("aaaa2222aaaa2222aaaa2222aaaa2222", 2, 11, 9);
    let a_inner = make_frag("aaaa3333aaaa3333aaaa3333aaaa3333", 3, 10, 7);
    let mut b_copy = make_frag("bbbb1111bbbb1111bbbb1111bbbb1111", 20, 31, 11);
    b_copy.subtree_hashes = vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 99];
    b_copy.stmt_hashes = vec![10, 20, 999, 30, 40, 50];

    let cfg = DuplicateConfig::default();
    let files = [
        ("crates/a/src/lib.rs", &[a_outer, a_mid, a_inner][..]),
        ("crates/b/src/lib.rs", &[b_copy][..]),
    ];

    let tier2 = detect_tier2_gapped(&files, &cfg, &BTreeMap::new());
    assert_eq!(tier2.len(), 1, "one Tier-2 cluster expected");
    assert_eq!(
        tier2[0].occurrences.len(),
        2,
        "overlapping same-file Tier-2 spans must collapse to one maximal occurrence per file"
    );
    assert_eq!(tier2[0].occurrences[0].fragment.span.line, 1);

    let tier3 = detect_tier3_near_miss(&files, &cfg, &BTreeMap::new());
    assert_eq!(tier3.len(), 1, "one Tier-3 cluster expected");
    assert_eq!(
        tier3[0].occurrences.len(),
        2,
        "overlapping same-file Tier-3 spans must collapse to one maximal occurrence per file"
    );
    assert_eq!(tier3[0].occurrences[0].fragment.span.line, 1);
}

#[rstest]
#[case::below_strict_tier3_min_sim_rejected(vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 99], 0.95, 0)]
#[case::at_strict_tier3_min_sim_accepted(vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10], 0.95, 1)]
fn tier3_min_sim_above_uncertain_band_is_strictly_enforced(
    #[case] other_hashes: Vec<u64>,
    #[case] tier3_min_sim: f64,
    #[case] expected_groups: usize,
) {
    let f1 = DuplicateFragment {
        language: "rust".to_owned(),
        digest: "1234aaaa1234aaaa1234aaaa1234aaaa".to_owned(),
        span: fake_span(1, 10),
        tokens: 55,
        lines: 10,
        tier: 1,
        scope: Some("strict_a".to_owned()),
        is_exported: false,
        ast_shape: 42,
        subtree_hashes: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
        stmt_hashes: Vec::new(),
        stmt_weights: Vec::new(),
    };
    let f2 = DuplicateFragment {
        language: "rust".to_owned(),
        digest: "5678bbbb5678bbbb5678bbbb5678bbbb".to_owned(),
        span: fake_span(20, 10),
        tokens: 55,
        lines: 10,
        tier: 1,
        scope: Some("strict_b".to_owned()),
        is_exported: false,
        ast_shape: 42,
        subtree_hashes: other_hashes,
        stmt_hashes: Vec::new(),
        stmt_weights: Vec::new(),
    };
    let cfg = DuplicateConfig {
        tier3_min_sim,
        ..DuplicateConfig::default()
    };
    let files = [
        ("crates/a/src/lib.rs", slice::from_ref(&f1)),
        ("crates/b/src/lib.rs", slice::from_ref(&f2)),
    ];
    let groups = detect_tier3_near_miss(&files, &cfg, &BTreeMap::new());
    assert_eq!(groups.len(), expected_groups, "strict tier3_min_sim check");
}

#[rstest]
#[case::zero_ratio(0.0, 10, 0)]
#[case::negative_ratio(-0.5, 10, 0)]
#[case::nan_ratio(f64::NAN, 10, 0)]
#[case::pos_inf(f64::INFINITY, 10, usize::try_from(u32::MAX).unwrap_or(usize::MAX))]
#[case::large_clamped(2.0, usize::try_from(u32::MAX).unwrap_or(usize::MAX), usize::try_from(u32::MAX).unwrap_or(usize::MAX))]
#[case::zero_len(0.75, 0, 0)]
#[case::exact_half(0.5, 8, 4)]
#[case::fractional_ceil(0.65, 10, 7)]
#[case::three_quarters(0.75, 5, 4)]
#[case::full_ratio(1.0, 1024, 1024)]
fn ceil_mul_decodes_exact_integer_ceilings(
    #[case] ratio: f64,
    #[case] len: usize,
    #[case] expected: usize,
) {
    assert_eq!(ceil_mul(ratio, len), expected);
}
