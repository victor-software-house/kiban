use std::collections::BTreeSet;

use kiban_core::diagnostic::Span;
use rstest::rstest;

use super::{CallSiteBag, compute_idf_weights, detect_call_site_outliers};
use crate::drift::DriftConfig;

fn make_bag(symbol: &str, path: &str, line: usize, tags: &[&str]) -> CallSiteBag {
    CallSiteBag {
        symbol: symbol.to_owned(),
        path: path.to_owned(),
        line,
        span: Span {
            line,
            column: 1,
            end_line: line,
            end_column: 10,
            byte_start: 0,
            byte_end: 0,
        },
        tags: tags
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<BTreeSet<_>>(),
    }
}

#[test]
fn missing_timeout_guard_surfaces_as_call_site_outlier() {
    let mut bags = Vec::new();
    for idx in 1..=9 {
        bags.push(make_bag(
            "http_fetch",
            "src/client.rs",
            idx * 5,
            &[
                "USAGE:call",
                "CONTEXT:if",
                "WRAP:timeout",
                "WRAP:error_check",
            ],
        ));
    }
    bags.push(make_bag(
        "http_fetch",
        "src/admin.rs",
        42,
        &["USAGE:call", "PARENT:expression_statement"],
    ));

    let idf = compute_idf_weights(&bags);
    assert!(idf.contains_key("WRAP:timeout"));

    let outliers = detect_call_site_outliers(&bags, &DriftConfig::default());
    assert_eq!(outliers.len(), 1, "one unguarded caller flagged");
    let hit = outliers.first().expect("outlier present");
    assert_eq!(hit.path, "src/admin.rs");
    assert!(
        hit.missing_tags.iter().any(|t| t == "WRAP:timeout"),
        "missing WRAP:timeout named: {:?}",
        hit.missing_tags
    );
}

#[rstest]
#[case::split_styles_no_dominant(10, 5, 0.80, 0)]
#[case::raised_min_sites_skips_small_sample(6, 12, 0.80, 0)]
fn outlier_gate_skips_split_styles_and_small_samples(
    #[case] total_sites: usize,
    #[case] min_sites: usize,
    #[case] dominant_ratio: f64,
    #[case] expected_count: usize,
) {
    let mut bags = Vec::new();
    if total_sites == 10 {
        // 3 styles (4 / 3 / 3) => largest share 0.40 < 0.80.
        for i in 0..4 {
            bags.push(make_bag(
                "dispatch",
                "src/a.rs",
                i + 1,
                &["USAGE:call", "WRAP:timeout"],
            ));
        }
        for i in 0..3 {
            bags.push(make_bag(
                "dispatch",
                "src/b.rs",
                i + 1,
                &["USAGE:assign", "WRAP:lock"],
            ));
        }
        for i in 0..3 {
            bags.push(make_bag(
                "dispatch",
                "src/c.rs",
                i + 1,
                &["USAGE:return", "WRAP:retry"],
            ));
        }
    } else {
        for i in 0..(total_sites - 1) {
            bags.push(make_bag(
                "dispatch",
                "src/a.rs",
                i + 1,
                &["USAGE:call", "WRAP:timeout"],
            ));
        }
        bags.push(make_bag("dispatch", "src/z.rs", 99, &["USAGE:return"]));
    }

    let cfg = DriftConfig {
        min_sites,
        dominant_ratio,
        ..DriftConfig::default()
    };
    let outliers = detect_call_site_outliers(&bags, &cfg);
    assert_eq!(outliers.len(), expected_count);
}
