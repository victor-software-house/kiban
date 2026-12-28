use std::{collections::BTreeMap, slice};

use kiban_core::{cache::DuplicateFragment, diagnostic::Span};

use super::{
    CloneOccurrence, TriageVerdict, classify_triage, detect_tier2_gapped, detect_tier3_near_miss,
    is_boilerplate_unit, rank_canonical_copy,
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
    assert_eq!(groups[0].tier, 2);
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
    assert_eq!(groups[0].tier, 3);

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
    };

    // File A has an outer span [1..12] and two nested inner spans [2..11] and
    // [3..10] that share edges transitively through File B [20..31].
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
