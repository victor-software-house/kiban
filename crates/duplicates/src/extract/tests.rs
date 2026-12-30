use indoc::indoc;
use kiban_syntax::{Parser, lang::Language};
use rstest::rstest;

use super::extract_fragments;
use crate::{
    config::DuplicateConfig,
    index::{CloneCluster, detect_clone_clusters},
};

fn clusters_for_files(
    lang: Language,
    sources: &[(&str, &str)],
    config: &DuplicateConfig,
) -> Vec<CloneCluster> {
    let mut parser = Parser::new();
    parser.set_language(&lang.grammar()).expect("grammar");
    let extracted: Vec<(&str, Vec<_>)> = sources
        .iter()
        .map(|&(path, src)| {
            let tree = parser.parse(src, None).expect("parse");
            let frags = extract_fragments(path, lang, &tree, src.as_bytes(), config);
            (path, frags)
        })
        .collect();
    let refs: Vec<(&str, &[_])> = extracted
        .iter()
        .map(|(path, frags)| (*path, frags.as_slice()))
        .collect();
    detect_clone_clusters(&refs, config)
}

#[rstest]
#[case::rust_mod_barrel(
    Language::Rust,
    "crates/a/src/lib.rs",
    "crates/b/src/lib.rs",
    indoc! {"
        pub mod alpha;
        pub mod beta;
        pub mod gamma;
        pub mod delta;
        pub mod epsilon;
        pub mod zeta;
        pub mod eta;
        pub mod theta;
    "},
    indoc! {"
        pub mod one;
        pub mod two;
        pub mod three;
        pub mod four;
        pub mod five;
        pub mod six;
        pub mod seven;
        pub mod eight;
    "}
)]
#[case::ts_reexport_barrel(
    Language::TypeScript,
    "packages/a/src/index.ts",
    "packages/b/src/index.ts",
    indoc! {r#"
        export * from "./alpha";
        export * from "./beta";
        export * from "./gamma";
        export * from "./delta";
        export { foo } from "./epsilon";
        export { bar } from "./zeta";
        export * from "./eta";
        export * from "./theta";
    "#},
    indoc! {r#"
        export * from "./one";
        export * from "./two";
        export * from "./three";
        export * from "./four";
        export { baz } from "./five";
        export { qux } from "./six";
        export * from "./seven";
        export * from "./eight";
    "#}
)]
fn structural_barrel_lists_produce_zero_clones(
    #[case] lang: Language,
    #[case] path_a: &str,
    #[case] path_b: &str,
    #[case] src_a: &str,
    #[case] src_b: &str,
) {
    let clusters = clusters_for_files(
        lang,
        &[(path_a, src_a), (path_b, src_b)],
        &DuplicateConfig::default(),
    );
    assert!(
        clusters.is_empty(),
        "barrel re-export/module lists must not trigger clones: {clusters:?}"
    );
}

fn build_raw_string_wrapper(fn_name: &str, params: [&str; 5], prefix: &str) -> String {
    let mut lines = Vec::with_capacity(34);
    lines.push(format!(
        "pub fn {fn_name}({}: &str, {}: &str, {}: &str, {}: &str, {}: &str) -> String {{",
        params[0], params[1], params[2], params[3], params[4]
    ));
    lines.push(r#"    format!(r#""#.to_owned());
    for idx in 1..=30 {
        lines.push(format!("        {prefix} {idx:02}"));
    }
    lines.push(format!(
        r##"    "#, {}, {}, {}, {}, {})"##,
        params[0], params[1], params[2], params[3], params[4]
    ));
    lines.push("}".to_owned());
    lines.join("\n")
}

#[test]
fn multiline_raw_string_wrappers_collapse_lines_by_default() {
    let src_a = build_raw_string_wrapper(
        "template_a",
        ["title", "subtitle", "footer", "author", "version"],
        "line",
    );
    let src_b = build_raw_string_wrapper(
        "template_b",
        ["header", "body", "note", "owner", "rev"],
        "row",
    );

    let default_cfg = DuplicateConfig::default();
    let collapsed = clusters_for_files(
        Language::Rust,
        &[("src/a.rs", &src_a), ("src/b.rs", &src_b)],
        &default_cfg,
    );
    assert!(
        collapsed.is_empty(),
        "multiline raw string wrappers must produce zero clones by default: {collapsed:?}"
    );

    let mut uncollapsed_cfg = default_cfg;
    uncollapsed_cfg.noise_guards.collapse_multiline_literals = false;
    let uncollapsed = clusters_for_files(
        Language::Rust,
        &[("src/a.rs", &src_a), ("src/b.rs", &src_b)],
        &uncollapsed_cfg,
    );
    assert_eq!(
        uncollapsed.len(),
        1,
        "disabling collapse_multiline_literals restores raw line counts"
    );
}

#[rstest]
#[case::rust_match_lookup(
    Language::Rust,
    "src/http.rs",
    indoc! {r#"
        pub fn status_label(code: u16) -> &'static str {
            match code {
                200 => "OK",
                201 => "Created",
                202 => "Accepted",
                204 => "No Content",
                301 => "Moved Permanently",
                302 => "Found",
                400 => "Bad Request",
                401 => "Unauthorized",
                403 => "Forbidden",
                404 => "Not Found",
                409 => "Conflict",
                500 => "Internal Server Error",
                502 => "Bad Gateway",
                503 => "Service Unavailable",
                _ => "Unknown",
            }
        }
    "#}
)]
#[case::ts_switch_lookup(
    Language::TypeScript,
    "src/http.ts",
    indoc! {r#"
        export function statusLabel(code: number): string {
            switch (code) {
                case 200: return "OK";
                case 201: return "Created";
                case 202: return "Accepted";
                case 204: return "No Content";
                case 301: return "Moved Permanently";
                case 302: return "Found";
                case 400: return "Bad Request";
                case 401: return "Unauthorized";
                case 403: return "Forbidden";
                case 404: return "Not Found";
                case 409: return "Conflict";
                case 500: return "Internal Server Error";
                case 502: return "Bad Gateway";
                case 503: return "Service Unavailable";
                default: return "Unknown";
            }
        }
    "#}
)]
fn trivial_lookup_switch_and_match_tables_produce_zero_clones(
    #[case] lang: Language,
    #[case] path: &str,
    #[case] src: &str,
) {
    let clusters = clusters_for_files(lang, &[(path, src)], &DuplicateConfig::default());
    assert!(
        clusters.is_empty(),
        "1-line lookup tables must produce zero clones by default: {clusters:?}"
    );
}

#[test]
fn tier3_detects_reordered_loops_and_tweaked_branch_clone_pair() {
    let src_a = indoc! {"
        pub fn reconcile_batch_a(items: &[i64], limit: i64) -> (i64, i64) {
            let mut kept = limit;
            let mut skipped = 0;
            for &val in items {
                if val <= limit {
                    kept += val;
                    skipped += 1;
                }
            }
            let mut bonus = 0;
            for &val in items {
                if val > 0 {
                    bonus += val * 2;
                }
            }
            (kept + bonus, skipped)
        }
    "};
    let src_b = indoc! {"
        pub fn reconcile_batch_b(rows: &[i64], cap: i64) -> (i64, i64) {
            let mut skipped = 0;
            let mut kept = cap;
            let mut bonus = 0;
            for &row in rows {
                if row > 0 {
                    bonus += row * 2;
                }
            }
            for &row in rows {
                if row < cap {
                    skipped += 1;
                    kept += row;
                }
            }
            (kept + bonus, skipped)
        }
    "};

    let clusters = clusters_for_files(
        Language::Rust,
        &[("src/batch_a.rs", src_a), ("src/batch_b.rs", src_b)],
        &DuplicateConfig::default(),
    );
    assert_eq!(
        clusters.len(),
        1,
        "reordered loops with tweaked branch must match in Tier 3: {clusters:?}"
    );
    assert_eq!(
        clusters[0].identity.tier, 3,
        "expected Tier-3 near-miss cluster"
    );
}

#[test]
fn rust_multiline_let_iterator_chain_extracts_as_candidate() {
    let src_a = indoc! {"
        pub fn pipeline_a(items: &[i64]) -> Vec<i64> {
            let filtered: Vec<i64> = items
                .iter()
                .copied()
                .filter(|&val| val > 10)
                .map(|val| val * 3 + 1)
                .collect();
            audit_alpha(&filtered);
            filtered
        }
    "};
    let src_b = indoc! {"
        pub fn pipeline_b(rows: &[i64]) -> Vec<i64> {
            let output: Vec<i64> = rows
                .iter()
                .copied()
                .filter(|&entry| entry > 10)
                .map(|entry| entry * 3 + 1)
                .collect();
            audit_beta(&output);
            output
        }
    "};

    let clusters = clusters_for_files(
        Language::Rust,
        &[("src/pipe_a.rs", src_a), ("src/pipe_b.rs", src_b)],
        &DuplicateConfig::default(),
    );
    assert_eq!(
        clusters.len(),
        1,
        "long Rust let_declaration iterator chain must be detected as a clone: {clusters:?}"
    );
    assert_eq!(
        clusters[0].identity.tier, 1,
        "exact iterator chain matches Tier 1"
    );
}

#[test]
fn adjacent_top_level_short_functions_do_not_form_cross_fn_windows() {
    let src_a = indoc! {"
        pub fn alpha_one(a: &str, b: &str) -> usize {
            a.len() + b.len()
        }

        pub fn alpha_two(a: &str, b: &str) -> bool {
            a.contains(b)
        }

        pub fn alpha_three(n: usize) -> usize {
            n + 1
        }
    "};
    let src_b = indoc! {"
        pub fn beta_one(x: &str, y: &str) -> usize {
            x.len() + y.len()
        }

        pub fn beta_two(x: &str, y: &str) -> bool {
            x.contains(y)
        }

        pub fn beta_three(m: usize) -> usize {
            m + 1
        }
    "};

    let clusters = clusters_for_files(
        Language::Rust,
        &[("src/stubs_a.rs", src_a), ("src/stubs_b.rs", src_b)],
        &DuplicateConfig::default(),
    );
    assert!(
        clusters.is_empty(),
        "adjacent short top-level functions must not be concatenated into a cross-function window: {clusters:?}"
    );
}
