use std::collections::BTreeSet;

use indoc::indoc;
use kiban_core::diagnostic::Span;
use kiban_syntax::lang::Language;
use rstest::rstest;

use super::{
    CallSiteBag, MAX_CLUSTER_BUCKETS, collect_wrapper_tags_for_lang, complete_linkage_cluster,
    compute_idf_weights, detect_call_site_outliers, extract::extract_call_site_bags_from_sources,
};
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

#[test]
fn clustering_caps_ubiquitous_symbols_with_too_many_distinct_tag_buckets() {
    let total = MAX_CLUSTER_BUCKETS + 4;
    let bags: Vec<CallSiteBag> = (0..total)
        .map(|idx| {
            let tag = format!("PARENT:kind_{idx}");
            make_bag("clone", "src/lib.rs", idx + 1, &[tag.as_str()])
        })
        .collect();
    let idf = compute_idf_weights(&bags);
    let clusters = complete_linkage_cluster(&bags, &idf, &DriftConfig::default());
    assert_eq!(clusters.len(), 1);
    assert_eq!(clusters.first().map(Vec::len), Some(total));
}

#[rstest]
#[case::timeout_mixed_case(Language::Rust, "fn f() { with_TIMEOUT(call()); }", "WRAP:timeout")]
#[case::retry_backoff(Language::Rust, "fn f() { run_Backoff(call()); }", "WRAP:retry")]
#[case::mutex_lock(Language::Rust, "fn f() { Mutex::lock(call()); }", "WRAP:lock")]
#[case::auth_check(Language::Rust, "fn f() { CHECK_PERM(call()); }", "WRAP:auth")]
#[case::go_err_check(
    Language::Go,
    indoc! {"
        package p
        func f() { if err != nil { return } }
    "},
    "WRAP:error_check"
)]
#[case::go_rlock(
    Language::Go,
    indoc! {"
        package p
        func f(mu *sync.RWMutex) { mu.RLock() }
    "},
    "WRAP:lock"
)]
#[case::ts_single_quoted_url_keeps_timeout(
    Language::TypeScript,
    "fetch('https://api.example.com', { timeout: 5000 })",
    "WRAP:timeout"
)]
#[case::ts_template_interpolation_keeps_timeout(
    Language::TypeScript,
    "const s = `lock ${withTimeout(call())}`;",
    "WRAP:timeout"
)]
#[case::py_floor_div_keeps_lock(
    Language::Python,
    indoc! {"
        n = total // 2
        with lock:
            call()
    "},
    "WRAP:lock"
)]
#[case::rust_multiline_string_keeps_following_lock(
    Language::Rust,
    indoc! {r#"
        fn f() {
            let s = "hello
        world";
            mu.lock();
        }
    "#},
    "WRAP:lock"
)]
#[case::rust_quote_char_keeps_following_lock(
    Language::Rust,
    r#"fn f() { let q = '"'; mu.lock(); }"#,
    "WRAP:lock"
)]
#[case::swift_string_interpolation_keeps_timeout(
    Language::Swift,
    r#"func f() { log("waiting \(withTimeout())") }"#,
    "WRAP:timeout"
)]
fn wrapper_tag_scan_detects_cross_language_guards(
    #[case] lang: Language,
    #[case] snippet: &str,
    #[case] expected: &str,
) {
    let mut tags = BTreeSet::new();
    collect_wrapper_tags_for_lang(lang, snippet, &mut tags);
    assert!(tags.contains(expected), "tags={tags:?} for {snippet:?}");
}

#[rstest]
#[case::skips_generic_stdlib_callee("iter", "src/client.rs", &["WRAP:error_check"], false, false, false, 0)]
#[case::skips_test_paths_by_default("http_fetch", "crates/cli/tests/it/http.rs", &["WRAP:timeout"], false, false, false, 0)]
#[case::skips_pure_usage_position_by_default("http_fetch", "src/client.rs", &["USAGE:call"], false, false, false, 0)]
#[case::opt_in_usage_position_flags_outlier("http_fetch", "src/client.rs", &["USAGE:call"], false, true, false, 1)]
#[case::opt_in_tests_flags_test_outlier("http_fetch", "crates/cli/tests/it/http.rs", &["WRAP:timeout"], true, false, false, 1)]
#[case::clear_ignore_callees_allows_iter("iter", "src/client.rs", &["WRAP:error_check"], false, false, true, 1)]
fn outlier_precision_filters_respect_defaults_and_overrides(
    #[case] symbol: &str,
    #[case] path: &str,
    #[case] dominant_tags: &[&str],
    #[case] include_tests: bool,
    #[case] include_usage_position: bool,
    #[case] clear_ignores: bool,
    #[case] expected: usize,
) {
    let mut bags: Vec<CallSiteBag> = (1..=8)
        .map(|idx| make_bag(symbol, path, idx * 4, dominant_tags))
        .collect();
    bags.push(make_bag(symbol, path, 99, &["USAGE:assign"]));

    let mut cfg = DriftConfig {
        include_tests,
        include_usage_position,
        ..DriftConfig::default()
    };
    if clear_ignores {
        cfg.ignore_callees.clear();
    }
    let outliers = detect_call_site_outliers(&bags, &cfg);
    assert_eq!(outliers.len(), expected, "outliers={outliers:?}");
}

const SYNTACTIC_POSITION_TAGS: &[&str] = &[
    "PARENT:expression_statement",
    "USAGE:call",
    "GRANDPARENT:block",
    "PREV:let_declaration",
    "NEXT:expression_statement",
];

#[rstest]
#[case::missing_auth_guard_flagged(
    &["WRAP:auth"],
    &[],
    Some(("src/export_order.rs", vec!["WRAP:auth".to_owned()]))
)]
#[case::all_unguarded_produces_zero_findings(&[], &[], None)]
#[case::same_guard_with_extra_usage_tag_produces_zero_findings(
    &["WRAP:auth"],
    &["WRAP:auth", "USAGE:return"],
    None
)]
fn syntactic_position_tags_do_not_hide_missing_safety_guard(
    #[case] dominant_extra: &[&str],
    #[case] fifth_extra: &[&str],
    #[case] expected: Option<(&str, Vec<String>)>,
) {
    let dominant_tags: Vec<&str> = SYNTACTIC_POSITION_TAGS
        .iter()
        .chain(dominant_extra.iter())
        .copied()
        .collect();
    let fifth_tags: Vec<&str> = SYNTACTIC_POSITION_TAGS
        .iter()
        .chain(fifth_extra.iter())
        .copied()
        .collect();

    let bags = vec![
        make_bag(
            "execute_order_mutation",
            "src/create_order.rs",
            10,
            &dominant_tags,
        ),
        make_bag(
            "execute_order_mutation",
            "src/update_order.rs",
            10,
            &dominant_tags,
        ),
        make_bag(
            "execute_order_mutation",
            "src/cancel_order.rs",
            10,
            &dominant_tags,
        ),
        make_bag(
            "execute_order_mutation",
            "src/refund_order.rs",
            10,
            &dominant_tags,
        ),
        make_bag(
            "execute_order_mutation",
            "src/export_order.rs",
            10,
            &fifth_tags,
        ),
    ];

    let outliers = detect_call_site_outliers(&bags, &DriftConfig::default());
    let actual = outliers
        .first()
        .map(|hit| (hit.path.as_str(), hit.missing_tags.clone()));
    assert_eq!(
        outliers.len(),
        usize::from(expected.is_some()),
        "outliers={outliers:?}"
    );
    assert_eq!(actual, expected, "outlier path and missing tags must match");
}

#[test]
fn transitive_wrapper_propagation_suppresses_false_outlier_call_for_helper_wrapped_guard() {
    let src = indoc! {"
        fn prepare_session() {
            authorize();
        }
        fn h1() { authorize(); write_db(); }
        fn h2() { authorize(); write_db(); }
        fn h3() { authorize(); write_db(); }
        fn h4() { authorize(); write_db(); }
        fn h5() { prepare_session(); write_db(); }
    "};
    let sources = [("src/service.rs", Language::Rust, src)];

    let cfg_transitive = DriftConfig::default();
    let bags = extract_call_site_bags_from_sources(&sources, &cfg_transitive);
    let outliers = detect_call_site_outliers(&bags, &cfg_transitive);
    assert!(
        outliers.is_empty(),
        "transitive_guard_hops=2 must propagate WRAP:auth from prepare_session into h5: {outliers:?}"
    );

    let cfg_direct = DriftConfig {
        transitive_guard_hops: 0,
        ..DriftConfig::default()
    };
    let direct_bags = extract_call_site_bags_from_sources(&sources, &cfg_direct);
    let direct_outliers = detect_call_site_outliers(&direct_bags, &cfg_direct);
    assert_eq!(
        direct_outliers.len(),
        1,
        "transitive_guard_hops=0 must flag h5 missing WRAP:auth"
    );
}

#[test]
fn non_auth_names_and_helper_local_error_checks_do_not_propagate_false_guards() {
    let src = indoc! {"
        fn parse_author() {
            // authorize in comment must not propagate
            format_name();
        }
        fn h1() { authorize(); write_db(); }
        fn h2() { authorize(); write_db(); }
        fn h3() { authorize(); write_db(); }
        fn h4() { authorize(); write_db(); }
        fn h5() { parse_author(); write_db(); }
    "};
    let cfg = DriftConfig::default();
    let bags = extract_call_site_bags_from_sources(&[("src/svc.rs", Language::Rust, src)], &cfg);
    let outliers = detect_call_site_outliers(&bags, &cfg);
    assert_eq!(
        outliers.len(),
        1,
        "helper named parse_author must not propagate WRAP:auth: {outliers:?}"
    );

    let auth_words = indoc! {"
        fn h1() { check_authorization(); write_db(); }
        fn h2() { requireAuthentication(); write_db(); }
        fn h3() { check_authorization(); write_db(); }
        fn h4() { requireAuthentication(); write_db(); }
        fn h5() { write_db(); }
    "};
    let word_bags =
        extract_call_site_bags_from_sources(&[("src/auth.rs", Language::Rust, auth_words)], &cfg);
    let word_outliers = detect_call_site_outliers(&word_bags, &cfg);
    assert_eq!(
        word_outliers.len(),
        1,
        "authorization/authentication guards must establish WRAP:auth consensus: {word_outliers:?}"
    );
}

#[rstest]
#[case::block_does_not_match_lock(Language::Rust, "fn f() { retry_block(|| run()); }", "WRAP:lock")]
#[case::lockfile_does_not_match_lock(
    Language::Rust,
    "fn f() { check_lockfile(path); }",
    "WRAP:lock"
)]
#[case::migration_guard_does_not_match_lock(
    Language::Rust,
    "fn f() { migration_guard(cfg); }",
    "WRAP:lock"
)]
#[case::string_literal_ignored(
    Language::Rust,
    r#"fn f() { log("timeout retry lock auth"); }"#,
    "WRAP:lock"
)]
#[case::line_comment_ignored(
    Language::Rust,
    indoc! {"
        fn f() {
            // acquire mutex lock with timeout
            call();
        }
    "},
    "WRAP:lock"
)]
#[case::python_hash_comment_ignored(
    Language::Python,
    indoc! {"
        # acquire lock with timeout
        call()
    "},
    "WRAP:lock"
)]
#[case::ts_template_fragment_ignored(
    Language::TypeScript,
    "const s = `lock ${withTimeout(call())}`;",
    "WRAP:lock"
)]
#[case::rust_multiline_string_ignored(
    Language::Rust,
    indoc! {r#"
        fn f() {
            let s = "lock
        mutex";
            call();
        }
    "#},
    "WRAP:lock"
)]
#[case::swift_string_literal_ignored(
    Language::Swift,
    r#"func f() { log("waiting for lock timeout") }"#,
    "WRAP:lock"
)]
fn wrapper_tag_scan_avoids_substring_and_comment_false_positives(
    #[case] lang: Language,
    #[case] snippet: &str,
    #[case] forbidden: &str,
) {
    let mut tags = BTreeSet::new();
    collect_wrapper_tags_for_lang(lang, snippet, &mut tags);
    assert!(
        !tags.contains(forbidden),
        "unexpected {forbidden} in tags={tags:?} for {snippet:?}"
    );
}

#[rstest]
#[case::tail_return_propagates_result(
    indoc! {"
        fn f5() -> Result<u32, Err> { parse_item() }
    "},
    0
)]
#[case::explicit_return_propagates_result(
    indoc! {"
        fn f5(flag: bool) -> Result<u32, Err> {
            if flag { return parse_item(); }
            Ok(0)
        }
    "},
    0
)]
#[case::ok_combinator_handles_result(
    indoc! {"
        fn f5() -> Option<u32> { parse_item().ok() }
    "},
    0
)]
#[case::match_handles_result(
    indoc! {"
        fn f5() -> u32 { match parse_item() { Ok(v) => v, Err(_) => 0 } }
    "},
    0
)]
#[case::let_else_handles_result(
    indoc! {"
        fn f5() -> u32 { let Ok(v) = parse_item() else { return 0; }; v }
    "},
    0
)]
#[case::await_combinator_handles_result(
    indoc! {"
        async fn f5() -> Result<u32, Err> { parse_item().await.map_err(|e| e) }
    "},
    0
)]
#[case::infallible_match_does_not_count_as_error_check(
    indoc! {"
        fn f5() -> u32 { match parse_item() { Kind::A => 1, _ => 2 } }
    "},
    1
)]
#[case::dropped_result_still_flagged(
    indoc! {"
        fn f5() { parse_item(); }
    "},
    1
)]
fn rust_result_propagation_and_combinators_avoid_false_try_outliers(
    #[case] fifth_fn: &str,
    #[case] expected_outliers: usize,
) {
    let peers = indoc! {"
        fn f1() -> Result<u32, Err> { let v = parse_item()?; Ok(v) }
        fn f2() -> Result<u32, Err> { let v = parse_item()?; Ok(v) }
        fn f3() -> Result<u32, Err> { let v = parse_item()?; Ok(v) }
        fn f4() -> Result<u32, Err> { let v = parse_item()?; Ok(v) }
    "};
    let src = [peers, fifth_fn].concat();
    let cfg = DriftConfig::default();
    let bags = extract_call_site_bags_from_sources(&[("src/parse.rs", Language::Rust, &src)], &cfg);
    let outliers = detect_call_site_outliers(&bags, &cfg);
    assert_eq!(
        outliers.len(),
        expected_outliers,
        "unexpected outliers for {fifth_fn:?}: {outliers:?}"
    );
}
