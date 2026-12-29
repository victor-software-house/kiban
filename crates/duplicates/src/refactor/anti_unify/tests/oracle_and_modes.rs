use std::collections::BTreeMap;

use indoc::{formatdoc, indoc};
use kiban_syntax::lang::Language;
use rstest::rstest;

use crate::refactor::{
    CloneSite, RefactorConfig, TypeOracle, plan_extract_refactor, plan_extract_refactor_with_oracle,
};

struct StubTypeOracle {
    by_token: BTreeMap<String, String>,
    queries: usize,
}

impl StubTypeOracle {
    fn from_pairs(pairs: &[(&str, &str)]) -> Self {
        Self {
            by_token: pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            queries: 0,
        }
    }
}

impl TypeOracle for StubTypeOracle {
    fn resolve_type(
        &mut self,
        _lang: Language,
        _rel_path: &str,
        source: &str,
        byte_offset: usize,
    ) -> Option<String> {
        self.queries += 1;
        let tail = source.get(byte_offset..)?;
        let ident: String = tail
            .chars()
            .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
            .collect();
        self.by_token.get(&ident).cloned()
    }
}

#[test]
fn type_oracle_unlocks_untyped_free_local_divergence_and_output_local() {
    let src_a = indoc! {"
        pub fn run_a(items: &[i64]) -> i64 {
            let bonus = load_bonus();
            let mut total = 0;
            for &val in items {
                if val > 10 {
                    total += val + bonus;
                }
            }
            total + 1
        }
    "};
    let src_b = indoc! {"
        pub fn run_b(items: &[i64]) -> i64 {
            let bonus = load_bonus();
            let mut sum = 0;
            for &row in items {
                if row > 25 {
                    sum += row + bonus;
                }
            }
            sum + 2
        }
    "};
    let start_a = src_a.find("let mut total").expect("start a");
    let end_a = src_a.rfind("    total + 1").expect("end a");
    let start_b = src_b.find("let mut sum").expect("start b");
    let end_b = src_b.rfind("    sum + 2").expect("end b");
    let sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: src_a.to_owned(),
            byte_start: start_a,
            byte_end: end_a,
            post_region_source: src_a[end_a..].to_owned(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: src_b.to_owned(),
            byte_start: start_b,
            byte_end: end_b,
            post_region_source: src_b[end_b..].to_owned(),
        },
    ];

    let without_oracle =
        plan_extract_refactor("sum_filtered", &sites, &[], &RefactorConfig::default())
            .expect("without oracle");
    assert!(
        !without_oracle.applicable,
        "untyped local + integer divergence must reject without oracle"
    );

    let mut oracle = StubTypeOracle::from_pairs(&[
        ("total", "i64"),
        ("sum", "i64"),
        ("10", "i64"),
        ("25", "i64"),
        ("bonus", "i64"),
    ]);
    let with_oracle = plan_extract_refactor_with_oracle(
        "sum_filtered",
        &sites,
        &[],
        &RefactorConfig::default(),
        Some(&mut oracle),
    )
    .expect("with oracle");
    assert!(
        with_oracle.applicable,
        "oracle must unlock extraction: {}",
        with_oracle.message
    );
    assert!(
        oracle.queries >= 3,
        "oracle queried lazily for unknown types"
    );
    let plan = with_oracle.edit_plan.expect("plan");
    let updated_a = plan.files[0].apply_to_str(src_a).expect("apply a");
    let expected_a = indoc! {"
        pub fn run_a(items: &[i64]) -> i64 {
            let bonus = load_bonus();
            let total = sum_filtered(items, bonus, 10);
            total + 1
        }

        pub fn sum_filtered(items: &[i64], bonus: i64, p0: i64) -> i64 {
            let mut total = 0;
            for &val in items {
                if val > p0 {
                    total += val + bonus;
                }
            }
            total
        }
    "};
    assert_eq!(updated_a, expected_a);
}

#[test]
fn rust_mutated_free_input_promotes_to_mut_ref_capture() {
    let src_a = indoc! {r#"
        pub fn collect_a(items: &[i64]) -> Vec<i64> {
            let mut out: Vec<i64> = Vec::new();
            for &val in items {
                if val > 0 {
                    out.push(val);
                    log_tag("a");
                }
            }
            out
        }
    "#};
    let src_b = indoc! {r#"
        pub fn collect_b(items: &[i64]) -> Vec<i64> {
            let mut out: Vec<i64> = Vec::new();
            for &row in items {
                if row > 0 {
                    out.push(row);
                    log_tag("b");
                }
            }
            out
        }
    "#};
    let start_a = src_a.find("for &val").expect("start a");
    let end_a = src_a.rfind("    out\n").expect("end a");
    let start_b = src_b.find("for &row").expect("start b");
    let end_b = src_b.rfind("    out\n").expect("end b");
    let sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: src_a.to_owned(),
            byte_start: start_a,
            byte_end: end_a,
            post_region_source: src_a[end_a..].to_owned(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: src_b.to_owned(),
            byte_start: start_b,
            byte_end: end_b,
            post_region_source: src_b[end_b..].to_owned(),
        },
    ];

    let outcome = plan_extract_refactor("push_positive", &sites, &[], &RefactorConfig::default())
        .expect("plan mut ref");
    assert!(outcome.applicable, "{}", outcome.message);
    let plan = outcome.edit_plan.expect("plan");
    let updated_a = plan.files[0].apply_to_str(src_a).expect("apply a");
    let expected_a = indoc! {r#"
        pub fn collect_a(items: &[i64]) -> Vec<i64> {
            let mut out: Vec<i64> = Vec::new();
            push_positive(items, &mut out, "a");
            out
        }

        pub fn push_positive(items: &[i64], out: &mut Vec<i64>, p0: &str) {
            for &val in items {
                if val > 0 {
                    out.push(val);
                    log_tag(p0);
                }
            }
        }
    "#};
    assert_eq!(updated_a, expected_a);
}

#[test]
fn ts_interpolated_template_string_keeps_internal_locals_and_multiline_indent() {
    let src_a = indoc! {"
        export function runA() {
          const a = load();
          log(`head
            ${a}
            tail`);
        }
    "};
    let src_b = indoc! {"
        export function runB() {
          const b = load();
          log(`head
            ${b}
            tail`);
        }
    "};
    let start_a = src_a.find("const a").expect("start a");
    let end_a = src_a.rfind('}').expect("end a");
    let start_b = src_b.find("const b").expect("start b");
    let end_b = src_b.rfind('}').expect("end b");
    let sites = vec![
        CloneSite {
            path: "src/a.ts".to_owned(),
            lang: Language::TypeScript,
            source: src_a.to_owned(),
            byte_start: start_a,
            byte_end: end_a,
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.ts".to_owned(),
            lang: Language::TypeScript,
            source: src_b.to_owned(),
            byte_start: start_b,
            byte_end: end_b,
            post_region_source: String::new(),
        },
    ];

    let outcome = plan_extract_refactor("logLoaded", &sites, &[], &RefactorConfig::default())
        .expect("plan ts template");
    assert!(outcome.applicable, "{}", outcome.message);
    assert_eq!(outcome.divergence_params, 0);
    let plan = outcome.edit_plan.expect("plan");
    let updated_a = plan.files[0].apply_to_str(src_a).expect("apply a");
    let expected_a = indoc! {"
        export function runA() {
          logLoaded();
        }

        export function logLoaded() {
          const a = load();
          log(`head
            ${a}
            tail`);
        }
    "};
    assert_eq!(updated_a, expected_a);
}

#[test]
fn ts_interpolated_template_with_differing_static_text_refuses_extraction() {
    let src_a = indoc! {"
        export function runA() {
          const a = load();
          log(`v ${a}`);
        }
    "};
    let src_b = indoc! {"
        export function runB() {
          const b = load();
          log(`w ${b}`);
        }
    "};
    let start_a = src_a.find("const a").expect("start a");
    let end_a = src_a.rfind('}').expect("end a");
    let start_b = src_b.find("const b").expect("start b");
    let end_b = src_b.rfind('}').expect("end b");
    let sites = vec![
        CloneSite {
            path: "src/a.ts".to_owned(),
            lang: Language::TypeScript,
            source: src_a.to_owned(),
            byte_start: start_a,
            byte_end: end_a,
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.ts".to_owned(),
            lang: Language::TypeScript,
            source: src_b.to_owned(),
            byte_start: start_b,
            byte_end: end_b,
            post_region_source: String::new(),
        },
    ];

    let outcome = plan_extract_refactor("logLoaded", &sites, &[], &RefactorConfig::default())
        .expect("plan differing ts template");
    assert!(
        !outcome.applicable,
        "differing static text inside interpolated template must not lift raw fragment: {:?}",
        outcome.edit_plan
    );
}

#[rstest]
#[case::rust_tuple(
    Language::Rust,
    "src/a.rs",
    "src/b.rs",
    indoc! {"
        pub fn stats_a(items: &[i64]) -> (i64, usize) {
            let mut total: i64 = 0;
            let mut count: usize = 0;
            for &val in items {
                if val > 0 {
                    total += val;
                    count += 1;
                }
            }
            total += 1;
            (total, count)
        }
    "},
    indoc! {"
        pub fn stats_b(items: &[i64]) -> (i64, usize) {
            let mut sum: i64 = 0;
            let mut seen: usize = 0;
            for &row in items {
                if row > 0 {
                    sum += row;
                    seen += 1;
                }
            }
            (sum, seen)
        }
    "},
    "let mut total",
    "    total += 1;",
    "let mut sum",
    "    (sum, seen)",
    indoc! {"
        pub fn stats_a(items: &[i64]) -> (i64, usize) {
            let (mut total, count) = calc_stats(items);
            total += 1;
            (total, count)
        }

        pub fn calc_stats(items: &[i64]) -> (i64, usize) {
            let mut total: i64 = 0;
            let mut count: usize = 0;
            for &val in items {
                if val > 0 {
                    total += val;
                    count += 1;
                }
            }
            (total, count)
        }
    "},
    indoc! {"
        use super::a::calc_stats;

        pub fn stats_b(items: &[i64]) -> (i64, usize) {
            let (sum, seen) = calc_stats(items);
            (sum, seen)
        }
    "}
)]
#[case::ts_tuple(
    Language::TypeScript,
    "src/a.ts",
    "src/b.ts",
    indoc! {"
        export function statsA(items: number[]) {
          let total = 0;
          let count = 0;
          for (const val of items) {
            if (val > 0) {
              total += val;
              count += 1;
            }
          }
          return total + count;
        }
    "},
    indoc! {"
        export function statsB(items: number[]) {
          let sum = 0;
          let seen = 0;
          for (const row of items) {
            if (row > 0) {
              sum += row;
              seen += 1;
            }
          }
          return sum + seen;
        }
    "},
    "let total",
    "  return total",
    "let sum",
    "  return sum",
    indoc! {"
        export function statsA(items: number[]) {
          const [total, count] = calc_stats(items);
          return total + count;
        }

        export function calc_stats(items: number[]) {
          let total = 0;
          let count = 0;
          for (const val of items) {
            if (val > 0) {
              total += val;
              count += 1;
            }
          }
          return [total, count] as const;
        }
    "},
    indoc! {r#"
        import { calc_stats } from "./a";

        export function statsB(items: number[]) {
          const [sum, seen] = calc_stats(items);
          return sum + seen;
        }
    "#}
)]
#[case::go_multi_return(
    Language::Go,
    "pkg/a.go",
    "pkg/b.go",
    indoc! {"
        package p
        func statsA(items []int64) (int64, int) {
            var total int64 = 0
            var count int = 0
            for _, val := range items {
                if val > 0 {
                    total += val
                    count += 1
                }
            }
            return total, count
        }
    "},
    indoc! {"
        package p
        func statsB(items []int64) (int64, int) {
            var sum int64 = 0
            var seen int = 0
            for _, row := range items {
                if row > 0 {
                    sum += row
                    seen += 1
                }
            }
            return sum, seen
        }
    "},
    "var total",
    "    return total",
    "var sum",
    "    return sum",
    indoc! {"
        package p
        func statsA(items []int64) (int64, int) {
            total, count := calc_stats(items)
            return total, count
        }

        func calc_stats(items []int64) (int64, int) {
        \tvar total int64 = 0
        \tvar count int = 0
        \tfor _, val := range items {
        \t    if val > 0 {
        \t        total += val
        \t        count += 1
        \t    }
        \t}
        \treturn total, count
        }
    "},
    indoc! {"
        package p
        func statsB(items []int64) (int64, int) {
            sum, seen := calc_stats(items)
            return sum, seen
        }
    "}
)]
#[expect(
    clippy::too_many_arguments,
    reason = "rstest table for multi-language tuple output extraction"
)]
fn multi_output_tuple_extraction_works_across_languages(
    #[case] lang: Language,
    #[case] path_a: &str,
    #[case] path_b: &str,
    #[case] src_a: &str,
    #[case] src_b: &str,
    #[case] start_marker_a: &str,
    #[case] end_marker_a: &str,
    #[case] start_marker_b: &str,
    #[case] end_marker_b: &str,
    #[case] expected_a: &str,
    #[case] expected_b: &str,
) {
    let start_a = src_a.find(start_marker_a).expect("start a");
    let end_a = src_a.rfind(end_marker_a).expect("end a");
    let start_b = src_b.find(start_marker_b).expect("start b");
    let end_b = src_b.rfind(end_marker_b).expect("end b");
    let sites = vec![
        CloneSite {
            path: path_a.to_owned(),
            lang,
            source: src_a.to_owned(),
            byte_start: start_a,
            byte_end: end_a,
            post_region_source: src_a[end_a..].to_owned(),
        },
        CloneSite {
            path: path_b.to_owned(),
            lang,
            source: src_b.to_owned(),
            byte_start: start_b,
            byte_end: end_b,
            post_region_source: src_b[end_b..].to_owned(),
        },
    ];

    let outcome = plan_extract_refactor("calc_stats", &sites, &[], &RefactorConfig::default())
        .expect("plan tuple");
    assert!(outcome.applicable, "{}", outcome.message);
    let plan = outcome.edit_plan.expect("plan");
    let updated_a = plan
        .files
        .iter()
        .find(|f| f.file_path.to_string_lossy() == path_a)
        .expect("file a")
        .apply_to_str(src_a)
        .expect("apply a");
    let updated_b = plan
        .files
        .iter()
        .find(|f| f.file_path.to_string_lossy() == path_b)
        .expect("file b")
        .apply_to_str(src_b)
        .expect("apply b");
    assert_eq!(updated_a, expected_a);
    assert_eq!(updated_b, expected_b);
}

#[rstest]
#[case::std_result_with_error_type("Result<i64, io::Error>", "Ok(total)")]
#[case::anyhow_result_alias("anyhow::Result<i64>", "Ok(total)")]
#[case::option_wrapper("Option<i64>", "Some(total)")]
fn rust_try_operator_with_output_forwards_enclosing_wrapper(
    #[case] enclosing_ret: &str,
    #[case] wrapped_tail: &str,
) {
    let src_a = formatdoc! {"
        pub fn parse_a(raw: &str) -> {enclosing_ret} {{
            let parsed: i64 = parse_num(raw)?;
            let total: i64 = parsed * 2;
            Ok(total + 1)
        }}
    "};
    let src_b = formatdoc! {"
        pub fn parse_b(raw: &str) -> {enclosing_ret} {{
            let num: i64 = parse_num(raw)?;
            let sum: i64 = num * 2;
            Ok(sum + 2)
        }}
    "};
    let start_a = src_a.find("let parsed").expect("start a");
    let end_a = src_a.rfind("    Ok(total").expect("end a");
    let start_b = src_b.find("let num").expect("start b");
    let end_b = src_b.rfind("    Ok(sum").expect("end b");
    let sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: src_a.clone(),
            byte_start: start_a,
            byte_end: end_a,
            post_region_source: src_a[end_a..].to_owned(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: src_b.clone(),
            byte_start: start_b,
            byte_end: end_b,
            post_region_source: src_b[end_b..].to_owned(),
        },
    ];

    let outcome = plan_extract_refactor("load_sum", &sites, &[], &RefactorConfig::default())
        .expect("plan try output");
    assert!(outcome.applicable, "{}", outcome.message);
    let updated_a = outcome.edit_plan.expect("plan").files[0]
        .apply_to_str(&src_a)
        .expect("apply a");
    let expected_a = formatdoc! {"
        pub fn parse_a(raw: &str) -> {enclosing_ret} {{
            let total = load_sum(raw)?;
            Ok(total + 1)
        }}

        pub fn load_sum(raw: &str) -> {enclosing_ret} {{
            let parsed: i64 = parse_num(raw)?;
            let total: i64 = parsed * 2;
            {wrapped_tail}
        }}
    "};
    assert_eq!(updated_a, expected_a);
}
