use indoc::indoc;
use kiban_syntax::lang::Language;
use rstest::rstest;

use super::{CloneSite, NotApplicableReason, PlacementCandidate, plan_extract_refactor};
use crate::refactor::RefactorConfig;

#[test]
fn near_miss_sites_anti_unify_into_shared_edit_plan_snapshot() {
    let src_a = indoc! {r#"
        pub fn check_billing(raw: &str) {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                log_error("billing");
            }
        }
    "#};
    let src_b = indoc! {r#"
        pub fn check_auth(raw: &str) {
            let cleaned = raw.trim();
            if cleaned.is_empty() {
                log_error("auth");
            }
        }
    "#};

    let start_a = src_a.find("let trimmed").expect("start a");
    let end_a = src_a.rfind('}').expect("end a");
    let start_b = src_b.find("let cleaned").expect("start b");
    let end_b = src_b.rfind('}').expect("end b");

    let sites = vec![
        CloneSite {
            path: "crates/billing/src/lib.rs".to_owned(),
            lang: Language::Rust,
            source: src_a.to_owned(),
            byte_start: start_a,
            byte_end: end_a,
            post_region_source: String::new(),
        },
        CloneSite {
            path: "crates/auth/src/lib.rs".to_owned(),
            lang: Language::Rust,
            source: src_b.to_owned(),
            byte_start: start_b,
            byte_end: end_b,
            post_region_source: String::new(),
        },
    ];
    let placements = vec![
        PlacementCandidate {
            path: "crates/billing/src/lib.rs".to_owned(),
            fan_in: 1,
            introduces_cycle: true,
        },
        PlacementCandidate {
            path: "crates/auth/src/lib.rs".to_owned(),
            fan_in: 9,
            introduces_cycle: false,
        },
    ];

    let outcome = plan_extract_refactor(
        "check_non_empty",
        &sites,
        &placements,
        &RefactorConfig::default(),
    )
    .expect("plan refactor");
    assert!(outcome.applicable, "extractable: {:?}", outcome.message);
    assert_eq!(outcome.divergence_params, 1, "one differing string literal");
    assert_eq!(
        outcome.target_module.as_deref(),
        Some("crates/auth/src/lib.rs"),
        "cycle-free highest fan-in module chosen"
    );
    let diff = outcome
        .edit_plan
        .expect("edit plan present")
        .combined_diff();
    insta::assert_snapshot!("anti_unify_shared_edit_plan", diff);
}

#[rstest]
#[case::too_many_params(
    r#"emit("a", "b", "c", "d", "e", "f");"#,
    r#"emit("1", "2", "3", "4", "5", "6");"#,
    "",
    RefactorConfig { max_total_params: 5, max_divergence_params: 10, ..RefactorConfig::default() },
    NotApplicableReason::TooManyParameters
)]
#[case::too_many_divergences(
    r#"emit("a", "b", "c", "d");"#,
    r#"emit("1", "2", "3", "4");"#,
    "",
    RefactorConfig::default(),
    NotApplicableReason::TooManyDivergences
)]
#[case::leaking_inner_locals(
    indoc! {"
        let a = 1;
        let b = 2;
        run(a, b);
    "},
    indoc! {"
        let a = 1;
        let b = 2;
        run(a, b);
    "},
    "use_both(a, b);",
    RefactorConfig::default(),
    NotApplicableReason::LeakingInnerLocal
)]
fn unsafe_or_low_roi_clones_return_structured_rejection(
    #[case] body_a: &str,
    #[case] body_b: &str,
    #[case] post: &str,
    #[case] cfg: RefactorConfig,
    #[case] expected: NotApplicableReason,
) {
    let sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: body_a.to_owned(),
            byte_start: 0,
            byte_end: body_a.len(),
            post_region_source: post.to_owned(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: body_b.to_owned(),
            byte_start: 0,
            byte_end: body_b.len(),
            post_region_source: post.to_owned(),
        },
    ];
    let outcome = plan_extract_refactor("shared", &sites, &[], &cfg).expect("plan");
    assert!(!outcome.applicable, "must reject: {outcome:?}");
    assert_eq!(
        outcome.not_applicable_reason,
        Some(expected),
        "reason mismatch: {}",
        outcome.message
    );
}
