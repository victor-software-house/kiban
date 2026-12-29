use std::collections::BTreeMap;

use indoc::indoc;
use kiban_syntax::lang::Language;

use crate::refactor::{
    CloneSite, RefactorConfig, TypeOracle, plan_extract_refactor, plan_extract_refactor_with_oracle,
};

struct StubOracle {
    by_token: BTreeMap<String, String>,
    queries: usize,
}

impl StubOracle {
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

impl TypeOracle for StubOracle {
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

#[test]
fn generic_context_blocks_oracle_type_resolution() {
    let src_a = indoc! {"
        pub fn run_a<T>(items: &[T]) -> usize {
            let extra = load_extra();
            log_item(items.len(), extra);
            items.len()
        }
    "};
    let src_b = indoc! {"
        pub fn run_b<T>(items: &[T]) -> usize {
            let extra = load_extra();
            log_item(items.len(), extra);
            items.len()
        }
    "};
    let start_a = src_a.find("log_item").expect("start a");
    let end_a = src_a.rfind("    items.len()").expect("end a");
    let start_b = src_b.find("log_item").expect("start b");
    let end_b = src_b.rfind("    items.len()").expect("end b");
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
    let mut oracle = StubOracle::from_pairs(&[("items", "&[T]"), ("extra", "T")]);
    let outcome = plan_extract_refactor_with_oracle(
        "log_pair",
        &sites,
        &[],
        &RefactorConfig::default(),
        Some(&mut oracle),
    )
    .expect("plan generic");
    assert!(
        !outcome.applicable,
        "generic context must block oracle types"
    );
    assert_eq!(
        oracle.queries, 0,
        "oracle must not be queried inside generics"
    );
}

#[test]
fn shadowed_untyped_local_and_direct_reassignment_reject_extraction() {
    let shadow_a = indoc! {r#"
        pub fn f_a() {
            let x: String = load();
            let x = x.len();
            if x > 0 { log_num(x); log_tag("a"); }
        }
    "#};
    let shadow_b = indoc! {r#"
        pub fn f_b() {
            let x: String = load();
            let x = x.len();
            if x > 0 { log_num(x); log_tag("b"); }
        }
    "#};
    let sites_shadow = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: shadow_a.to_owned(),
            byte_start: shadow_a.find("if x").expect("start a"),
            byte_end: shadow_a.rfind('}').expect("end a"),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: shadow_b.to_owned(),
            byte_start: shadow_b.find("if x").expect("start b"),
            byte_end: shadow_b.rfind('}').expect("end b"),
            post_region_source: String::new(),
        },
    ];
    let shadow_outcome =
        plan_extract_refactor("log_x", &sites_shadow, &[], &RefactorConfig::default())
            .expect("plan shadow");
    assert!(
        !shadow_outcome.applicable,
        "shadowed untyped local must clear stale String annotation"
    );

    let go_a = indoc! {r#"
        package p
        func runA(items []int) int {
            var total int = 0
            for _, v := range items {
                total += v
                logTag("a")
            }
            return total
        }
    "#};
    let go_b = indoc! {r#"
        package p
        func runB(items []int) int {
            var total int = 0
            for _, v := range items {
                total += v
                logTag("b")
            }
            return total
        }
    "#};
    let end_go_a = go_a.rfind("    return total").expect("end a");
    let end_go_b = go_b.rfind("    return total").expect("end b");
    let sites_go = vec![
        CloneSite {
            path: "pkg/a.go".to_owned(),
            lang: Language::Go,
            source: go_a.to_owned(),
            byte_start: go_a.find("for _").expect("start a"),
            byte_end: end_go_a,
            post_region_source: go_a[end_go_a..].to_owned(),
        },
        CloneSite {
            path: "pkg/b.go".to_owned(),
            lang: Language::Go,
            source: go_b.to_owned(),
            byte_start: go_b.find("for _").expect("start b"),
            byte_end: end_go_b,
            post_region_source: go_b[end_go_b..].to_owned(),
        },
    ];
    let go_outcome = plan_extract_refactor("acc", &sites_go, &[], &RefactorConfig::default())
        .expect("plan go assign");
    assert!(
        !go_outcome.applicable,
        "directly reassigned free input must reject extraction"
    );
}

#[test]
fn mismatched_fallible_wrappers_reject_try_output_extraction() {
    let src_a = indoc! {"
        pub fn parse_a(raw: &str) -> Result<i64, io::Error> {
            let parsed: i64 = parse_num(raw)?;
            let total: i64 = parsed * 2;
            Ok(total + 1)
        }
    "};
    let src_b = indoc! {"
        pub fn parse_b(raw: &str) -> anyhow::Result<i64> {
            let num: i64 = parse_num(raw)?;
            let sum: i64 = num * 2;
            Ok(sum + 2)
        }
    "};
    let start_a = src_a.find("let parsed").expect("start a");
    let end_a = src_a.rfind("    Ok(total").expect("end a");
    let start_b = src_b.find("let num").expect("start b");
    let end_b = src_b.rfind("    Ok(sum").expect("end b");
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
    let outcome = plan_extract_refactor("load_sum", &sites, &[], &RefactorConfig::default())
        .expect("plan mismatch");
    assert!(
        !outcome.applicable,
        "mismatched Result wrappers must not invent Box<dyn Error>"
    );
}
