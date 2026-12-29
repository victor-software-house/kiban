mod edge_cases;
mod edge_guards;
mod extract_modes;
mod macro_guards;
mod mutation_cases;
mod oracle_and_modes;

use indoc::{formatdoc, indoc};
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
#[case::single_leaking_inner_local(
    indoc! {"
        let a = compute(1);
        run(a);
    "},
    indoc! {"
        let a = compute(2);
        run(a);
    "},
    "consume(a);",
    RefactorConfig::default(),
    NotApplicableReason::LeakingInnerLocal
)]
#[case::diverging_callee_rejected(
    r#"foo("a", "b"); log_one("x");"#,
    r#"bar("a", "b"); log_one("x");"#,
    "",
    RefactorConfig::default(),
    NotApplicableReason::IncompatibleStructure
)]
#[case::diverging_method_field_rejected(
    r#"item.alpha("a"); log_one("x");"#,
    r#"item.beta("a"); log_one("x");"#,
    "",
    RefactorConfig::default(),
    NotApplicableReason::IncompatibleStructure
)]
#[case::too_short_low_roi(
    r#"go("a");"#,
    r#"go("b");"#,
    "",
    RefactorConfig { min_body_leaves: 10, ..RefactorConfig::default() },
    NotApplicableReason::LowRoi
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

#[rstest]
#[case::typescript_cross_file(
    Language::TypeScript,
    "src/a.ts",
    "src/b.ts",
    r#"const x = raw.trim(); if (x.length === 0) { report("a"); }"#,
    r#"const y = raw.trim(); if (y.length === 0) { report("b"); }"#,
    r#"import { shared_fn } from "./a";"#
)]
#[case::luau_same_file(
    Language::Luau,
    "src/a.luau",
    "src/a.luau",
    indoc! {r#"
        local x = trim(raw)
        if x == "" then report("a") end
    "#},
    indoc! {r#"
        local y = trim(raw)
        if y == "" then report("b") end
    "#},
    "local function shared_fn(raw, p0)"
)]
#[case::go_same_package_typed(
    Language::Go,
    "pkg/a.go",
    "pkg/b.go",
    indoc! {r#"
        package p
        func runA(raw string) {
            trimmed := trim(raw)
            if len(trimmed) == 0 { report("a") }
        }
    "#},
    indoc! {r#"
        package p
        func runB(raw string) {
            cleaned := trim(raw)
            if len(cleaned) == 0 { report("b") }
        }
    "#},
    "func shared_fn(raw string, p0 string)"
)]
fn polyglot_anti_unification_renders_typed_helpers_and_imports(
    #[case] lang: Language,
    #[case] path_a: &str,
    #[case] path_b: &str,
    #[case] body_a: &str,
    #[case] body_b: &str,
    #[case] expected_fragment: &str,
) {
    let (sites, placements) = if lang == Language::Go {
        let start_a = body_a.find("trimmed").expect("go start a");
        let end_a = body_a.rfind('}').expect("go end a");
        let start_b = body_b.find("cleaned").expect("go start b");
        let end_b = body_b.rfind('}').expect("go end b");
        (
            vec![
                CloneSite {
                    path: path_a.to_owned(),
                    lang,
                    source: body_a.to_owned(),
                    byte_start: start_a,
                    byte_end: end_a,
                    post_region_source: String::new(),
                },
                CloneSite {
                    path: path_b.to_owned(),
                    lang,
                    source: body_b.to_owned(),
                    byte_start: start_b,
                    byte_end: end_b,
                    post_region_source: String::new(),
                },
            ],
            Vec::new(),
        )
    } else if path_a == path_b {
        let combined = [body_a, "-- gap", body_b].join("\n");
        let start_b = combined.find(body_b).expect("luau start b");
        (
            vec![
                CloneSite {
                    path: path_a.to_owned(),
                    lang,
                    source: combined.clone(),
                    byte_start: 0,
                    byte_end: body_a.len(),
                    post_region_source: String::new(),
                },
                CloneSite {
                    path: path_b.to_owned(),
                    lang,
                    source: combined,
                    byte_start: start_b,
                    byte_end: start_b + body_b.len(),
                    post_region_source: String::new(),
                },
            ],
            Vec::new(),
        )
    } else {
        (
            vec![
                CloneSite {
                    path: path_a.to_owned(),
                    lang,
                    source: body_a.to_owned(),
                    byte_start: 0,
                    byte_end: body_a.len(),
                    post_region_source: String::new(),
                },
                CloneSite {
                    path: path_b.to_owned(),
                    lang,
                    source: body_b.to_owned(),
                    byte_start: 0,
                    byte_end: body_b.len(),
                    post_region_source: String::new(),
                },
            ],
            Vec::new(),
        )
    };
    let outcome =
        plan_extract_refactor("shared_fn", &sites, &placements, &RefactorConfig::default())
            .expect("plan");
    assert!(
        outcome.applicable,
        "expected applicable: {}",
        outcome.message
    );
    let diff = outcome.edit_plan.expect("edit plan").combined_diff();
    assert!(
        diff.contains(expected_fragment),
        "expected {expected_fragment:?} in diff: {diff}"
    );
}

#[rstest]
#[case::unsupported_bash(Language::Bash, "a.sh", "b.sh")]
#[case::unsupported_swift(Language::Swift, "a.swift", "b.swift")]
#[case::cross_package_go(Language::Go, "pkg/a/a.go", "pkg/b/b.go")]
#[case::cross_file_luau(Language::Luau, "src/a.luau", "src/b.luau")]
#[case::rust_unproven_free_input(Language::Rust, "src/a.rs", "src/b.rs")]
fn unsupported_languages_and_unproven_types_are_rejected(
    #[case] lang: Language,
    #[case] path_a: &str,
    #[case] path_b: &str,
) {
    let (body_a, body_b) = match lang {
        Language::Luau => (
            r#"local x = trim(raw); if x == "" then report("a") end"#,
            r#"local y = trim(raw); if y == "" then report("b") end"#,
        ),
        Language::Rust => (
            r#"let x = unknown_var.trim(); if x.is_empty() { report("a"); }"#,
            r#"let y = unknown_var.trim(); if y.is_empty() { report("b"); }"#,
        ),
        Language::Bash
        | Language::Nix
        | Language::Toml
        | Language::Yaml
        | Language::Python
        | Language::Swift
        | Language::Go
        | Language::TypeScript
        | Language::Tsx => (
            r#"trimmed := trim(raw); if len(trimmed) == 0 { report("a") }"#,
            r#"cleaned := trim(raw); if len(cleaned) == 0 { report("b") }"#,
        ),
    };
    let sites = vec![
        CloneSite {
            path: path_a.to_owned(),
            lang,
            source: body_a.to_owned(),
            byte_start: 0,
            byte_end: body_a.len(),
            post_region_source: String::new(),
        },
        CloneSite {
            path: path_b.to_owned(),
            lang,
            source: body_b.to_owned(),
            byte_start: 0,
            byte_end: body_b.len(),
            post_region_source: String::new(),
        },
    ];
    let outcome =
        plan_extract_refactor("shared_fn", &sites, &[], &RefactorConfig::default()).expect("plan");
    assert!(!outcome.applicable);
    assert_eq!(
        outcome.not_applicable_reason,
        Some(NotApplicableReason::IncompatibleStructure)
    );
}

#[test]
fn rust_cross_file_import_places_use_after_inner_docs_and_attrs() {
    let src_a = indoc! {r#"
        //! Module doc comment.
        #![allow(dead_code)]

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
    let placements = vec![PlacementCandidate {
        path: "crates/auth/src/lib.rs".to_owned(),
        fan_in: 5,
        introduces_cycle: false,
    }];
    let outcome = plan_extract_refactor(
        "check_non_empty",
        &sites,
        &placements,
        &RefactorConfig::default(),
    )
    .expect("plan");
    assert!(outcome.applicable, "{}", outcome.message);
    let plan = outcome.edit_plan.expect("edit plan");
    let billing = plan
        .files
        .iter()
        .find(|f| f.file_path.to_string_lossy().contains("billing"))
        .expect("billing file");
    let updated = billing.apply_to_str(src_a).expect("apply");
    let attr_pos = updated.find("#![allow(dead_code)]").expect("attr");
    let use_pos = updated.find("use auth::check_non_empty;").expect("use");
    assert!(use_pos > attr_pos, "use must follow #![...]: {updated}");
}

#[test]
fn extracted_helper_preserves_multiline_raw_string_verbatim() {
    let raw_lit = multiline_raw_fixture();
    let src_a = formatdoc! {r#"
        pub fn render_a(raw: &str) {{
            let tpl = {raw_lit};
            log_rendered(tpl, raw, "a");
        }}
    "#};
    let src_b = formatdoc! {r#"
        pub fn render_b(raw: &str) {{
            let msg = {raw_lit};
            log_rendered(msg, raw, "b");
        }}
    "#};
    let start_a = src_a.find("let tpl").expect("start a");
    let end_a = src_a.rfind('}').expect("end a");
    let start_b = src_b.find("let msg").expect("start b");
    let end_b = src_b.rfind('}').expect("end b");
    let sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: src_a.clone(),
            byte_start: start_a,
            byte_end: end_a,
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: src_b,
            byte_start: start_b,
            byte_end: end_b,
            post_region_source: String::new(),
        },
    ];
    let outcome = plan_extract_refactor("emit_tpl", &sites, &[], &RefactorConfig::default())
        .expect("plan raw string refactor");
    assert!(outcome.applicable, "{}", outcome.message);
    let plan = outcome.edit_plan.expect("edit plan");
    let updated_a = plan.files[0].apply_to_str(&src_a).expect("apply a");
    assert!(
        updated_a.contains(raw_lit),
        "multiline raw string must remain byte-for-byte identical: {updated_a}"
    );
}

fn multiline_raw_fixture() -> &'static str {
    indoc! {r##"
        r#"first  
        col0
            indented  
        "#
    "##}
    .trim_end_matches('\n')
}
