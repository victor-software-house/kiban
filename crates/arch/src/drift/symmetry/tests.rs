use std::collections::BTreeSet;

use kiban_core::diagnostic::Span;

use super::{
    RULE_AXIS_COVERAGE, RULE_CACHE_SYMMETRY, RULE_PAIRED_WRITES, cache_segment_prefix,
    check_axis_coverage, check_cache_symmetry, check_paired_writes,
};
use crate::drift::{
    DriftConfig,
    footprints::{FunctionFootprint, cluster_resource_footprints},
};

fn fp(
    path: &str,
    symbol: &str,
    line: usize,
    resources: &[&str],
    axes: &[&str],
    writes: &[&str],
    purges: &[&str],
) -> FunctionFootprint {
    FunctionFootprint {
        path: path.to_owned(),
        symbol: symbol.to_owned(),
        line,
        span: Span {
            line,
            column: 1,
            end_line: line,
            end_column: 20,
            byte_start: 0,
            byte_end: 0,
        },
        resources: resources
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<BTreeSet<_>>(),
        axes: axes
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<BTreeSet<_>>(),
        written_tables: writes
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<BTreeSet<_>>(),
        purged_caches: purges
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<BTreeSet<_>>(),
        impl_traits: Vec::new(),
        direct_callees: BTreeSet::new(),
        has_error_path: false,
        error_cleanup_actions: BTreeSet::new(),
    }
}

#[test]
fn axis_coverage_flags_handler_skipping_auth_in_4_of_5_peers() {
    let footprints = vec![
        fp(
            "src/orders.rs",
            "create_order",
            10,
            &["table:orders"],
            &["auth", "logging"],
            &["table:orders"],
            &[],
        ),
        fp(
            "src/orders.rs",
            "update_order",
            20,
            &["table:orders"],
            &["auth", "logging"],
            &["table:orders"],
            &[],
        ),
        fp(
            "src/orders.rs",
            "cancel_order",
            30,
            &["table:orders"],
            &["auth", "logging"],
            &["table:orders"],
            &[],
        ),
        fp(
            "src/orders.rs",
            "refund_order",
            40,
            &["table:orders"],
            &["auth", "logging"],
            &["table:orders"],
            &[],
        ),
        fp(
            "src/orders.rs",
            "backfill_order",
            50,
            &["table:orders"],
            &["logging"],
            &["table:orders"],
            &[],
        ),
    ];
    let cfg = DriftConfig::default();
    let clusters = cluster_resource_footprints(&footprints, &cfg);
    let diags = check_axis_coverage(&clusters, &footprints, &cfg);
    assert_eq!(diags.len(), 1);
    let d = diags.first().expect("axis diag");
    assert_eq!(d.rule_id, RULE_AXIS_COVERAGE);
    insta::assert_snapshot!("axis_coverage_missing_auth", d.message);
}

#[test]
fn cache_symmetry_and_paired_writes_flag_missing_invalidation_and_partner() {
    assert_eq!(cache_segment_prefix("cache:user:42"), "cache:user:");
    assert_eq!(cache_segment_prefix("cache:user:*"), "cache:user:");

    let footprints = vec![
        fp(
            "src/users.rs",
            "update_email",
            10,
            &["table:users", "table:audit_log", "cache:user:1"],
            &[],
            &["table:users", "table:audit_log"],
            &["cache:user:1"],
        ),
        fp(
            "src/users.rs",
            "update_name",
            25,
            &["table:users", "table:audit_log", "cache:user:2"],
            &[],
            &["table:users", "table:audit_log"],
            &["cache:user:2"],
        ),
        fp(
            "src/users.rs",
            "update_avatar",
            40,
            &["table:users"],
            &[],
            &["table:users"],
            &[],
        ),
    ];
    let cfg = DriftConfig::default();
    let cache_diags = check_cache_symmetry(&footprints, &cfg);
    assert_eq!(cache_diags.len(), 1);
    assert_eq!(
        cache_diags.first().map(|d| d.rule_id.as_str()),
        Some(RULE_CACHE_SYMMETRY)
    );

    let paired_diags = check_paired_writes(&footprints, &cfg);
    assert_eq!(paired_diags.len(), 1);
    assert_eq!(
        paired_diags.first().map(|d| d.rule_id.as_str()),
        Some(RULE_PAIRED_WRITES)
    );
}

#[test]
fn sibling_drift_skips_struct_update_syntax_and_recognizes_shorthand_fields() {
    use indoc::indoc;
    use kiban_syntax::lang::Language;

    use super::{RULE_SIBLING_DRIFT, check_sibling_drift_sources};

    let src = indoc! {"
        pub fn build(a: u32, b: u32) -> [Cfg; 4] {
            [
                Cfg { a, b },
                Cfg { a: 1, b: 2 },
                Cfg { a: 3, ..Cfg::default() },
                Cfg { a: 4, b: 5 },
            ]
        }
    "};

    let diags = check_sibling_drift_sources(
        &[("src/cfg.rs", Language::Rust, src)],
        &DriftConfig::default(),
    );
    assert!(
        diags.iter().all(|d| d.rule_id != RULE_SIBLING_DRIFT),
        "struct update syntax `..Cfg::default()` and shorthand `a, b` must not trigger sibling-omission: {diags:?}"
    );

    let real_omission = indoc! {"
        pub fn build() -> [Cfg; 3] {
            [
                Cfg { a: 1, b: 2 },
                Cfg { a: 3, b: 4 },
                Cfg { a: 5 },
            ]
        }
    "};
    let prod_diags = check_sibling_drift_sources(
        &[("src/cfg.rs", Language::Rust, real_omission)],
        &DriftConfig::default(),
    );
    assert_eq!(
        prod_diags.len(),
        1,
        "true field omission without ..base must still fire: {prod_diags:?}"
    );
    let test_diags = check_sibling_drift_sources(
        &[("crates/cli/tests/it/cfg.rs", Language::Rust, real_omission)],
        &DriftConfig::default(),
    );
    assert!(
        test_diags.is_empty(),
        "test files skipped by default when include_tests is false"
    );
}
