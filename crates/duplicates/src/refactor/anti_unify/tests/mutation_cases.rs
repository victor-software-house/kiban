use std::collections::BTreeMap;

use indoc::indoc;
use kiban_syntax::lang::Language;
use rstest::rstest;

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
fn go_generic_context_blocks_oracle_type_resolution() {
    let src_a = indoc! {"
        package p
        func runA[T any](items []T) int {
            extra := loadExtra()
            logItem(len(items), extra)
            return len(items)
        }
    "};
    let src_b = indoc! {"
        package p
        func runB[T any](items []T) int {
            extra := loadExtra()
            logItem(len(items), extra)
            return len(items)
        }
    "};
    let sites = vec![
        CloneSite {
            path: "pkg/a.go".to_owned(),
            lang: Language::Go,
            source: src_a.to_owned(),
            byte_start: src_a.find("logItem").expect("start a"),
            byte_end: src_a.rfind("    return len").expect("end a"),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "pkg/b.go".to_owned(),
            lang: Language::Go,
            source: src_b.to_owned(),
            byte_start: src_b.find("logItem").expect("start b"),
            byte_end: src_b.rfind("    return len").expect("end b"),
            post_region_source: String::new(),
        },
    ];
    let mut oracle = StubOracle::from_pairs(&[("items", "[]T"), ("extra", "T")]);
    let outcome = plan_extract_refactor_with_oracle(
        "log_pair",
        &sites,
        &[],
        &RefactorConfig::default(),
        Some(&mut oracle),
    )
    .expect("plan go generic");
    assert!(
        !outcome.applicable,
        "Go generic context must block oracle types"
    );
    assert_eq!(
        oracle.queries, 0,
        "oracle must not be queried in Go generics"
    );

    let recv_a = indoc! {"
        package p
        func (s *Stack[T]) PushA(item T) {
            extra := loadExtra()
            logItem(item, extra)
        }
    "};
    let recv_b = indoc! {"
        package p
        func (s *Stack[T]) PushB(item T) {
            extra := loadExtra()
            logItem(item, extra)
        }
    "};
    let recv_sites = vec![
        CloneSite {
            path: "pkg/a.go".to_owned(),
            lang: Language::Go,
            source: recv_a.to_owned(),
            byte_start: recv_a.find("logItem").expect("start a"),
            byte_end: recv_a.rfind('}').expect("end a"),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "pkg/b.go".to_owned(),
            lang: Language::Go,
            source: recv_b.to_owned(),
            byte_start: recv_b.find("logItem").expect("start b"),
            byte_end: recv_b.rfind('}').expect("end b"),
            post_region_source: String::new(),
        },
    ];
    let mut recv_oracle = StubOracle::from_pairs(&[("item", "T"), ("extra", "T")]);
    let recv_outcome = plan_extract_refactor_with_oracle(
        "log_recv",
        &recv_sites,
        &[],
        &RefactorConfig::default(),
        Some(&mut recv_oracle),
    )
    .expect("plan go generic receiver");
    assert!(
        !recv_outcome.applicable && recv_oracle.queries == 0,
        "Go generic receiver method must block oracle and syntax T"
    );
}

struct ReassignCase {
    lang: Language,
    path_a: &'static str,
    path_b: &'static str,
    src_a: &'static str,
    src_b: &'static str,
    start_marker: &'static str,
    end_marker: &'static str,
}

#[rstest]
#[case::go_inc_statement(ReassignCase {
    lang: Language::Go,
    path_a: "pkg/a.go",
    path_b: "pkg/b.go",
    src_a: indoc! {r#"
        package p
        func runA() int {
            var count int = 0
            if ready() { count++; logTag("a") }
            return count
        }
    "#},
    src_b: indoc! {r#"
        package p
        func runB() int {
            var count int = 0
            if ready() { count++; logTag("b") }
            return count
        }
    "#},
    start_marker: "if ready",
    end_marker: "    return count",
})]
#[case::go_multi_target_swap(ReassignCase {
    lang: Language::Go,
    path_a: "pkg/a.go",
    path_b: "pkg/b.go",
    src_a: indoc! {r#"
        package p
        func runA() (int, int) {
            var (
                left int = 1
                right int = 2
            )
            if ready() { left, right = right, left; logTag("a") }
            return left, right
        }
    "#},
    src_b: indoc! {r#"
        package p
        func runB() (int, int) {
            var (
                left int = 1
                right int = 2
            )
            if ready() { left, right = right, left; logTag("b") }
            return left, right
        }
    "#},
    start_marker: "if ready",
    end_marker: "    return left",
})]
#[case::ts_reassigned_capture(ReassignCase {
    lang: Language::TypeScript,
    path_a: "src/a.ts",
    path_b: "src/b.ts",
    src_a: indoc! {r#"
        export function runA() {
          let count = 0;
          if (ready()) { count += 1; logTag("a"); }
          return count;
        }
    "#},
    src_b: indoc! {r#"
        export function runB() {
          let count = 0;
          if (ready()) { count += 1; logTag("b"); }
          return count;
        }
    "#},
    start_marker: "if (ready",
    end_marker: "  return count",
})]
#[case::luau_multi_target_reassign(ReassignCase {
    lang: Language::Luau,
    path_a: "src/a.luau",
    path_b: "src/a.luau",
    src_a: indoc! {r#"
        local left, right = 1, 2
        if ready() then left, right = right, left; logTag("a") end
    "#},
    src_b: indoc! {r#"
        local left, right = 1, 2
        if ready() then left, right = right, left; logTag("b") end
    "#},
    start_marker: "if ready",
    end_marker: "end",
})]
#[case::go_if_header_assign(ReassignCase {
    lang: Language::Go,
    path_a: "pkg/a.go",
    path_b: "pkg/b.go",
    src_a: indoc! {r#"
        package p
        func runA() int {
            var val int = 0
            if val, _ = load(); val > 0 { logTag("a") }
            return val
        }
    "#},
    src_b: indoc! {r#"
        package p
        func runB() int {
            var val int = 0
            if val, _ = load(); val > 0 { logTag("b") }
            return val
        }
    "#},
    start_marker: "if val",
    end_marker: "    return val",
})]
#[case::ts_nullish_compound_assign(ReassignCase {
    lang: Language::TypeScript,
    path_a: "src/a.ts",
    path_b: "src/b.ts",
    src_a: indoc! {r#"
        export function runA() {
          let label: string | null = null;
          if (ready()) { label ??= "fallback"; logTag("a"); }
          return label;
        }
    "#},
    src_b: indoc! {r#"
        export function runB() {
          let label: string | null = null;
          if (ready()) { label ??= "fallback"; logTag("b"); }
          return label;
        }
    "#},
    start_marker: "if (ready",
    end_marker: "  return label",
})]
#[case::luau_concat_compound_assign(ReassignCase {
    lang: Language::Luau,
    path_a: "src/a.luau",
    path_b: "src/a.luau",
    src_a: indoc! {r#"
        local msg = "init"
        if ready() then msg ..= "!"; logTag("a") end
    "#},
    src_b: indoc! {r#"
        local msg = "init"
        if ready() then msg ..= "!"; logTag("b") end
    "#},
    start_marker: "if ready",
    end_marker: "end",
})]
#[case::go_range_assign_header(ReassignCase {
    lang: Language::Go,
    path_a: "pkg/a.go",
    path_b: "pkg/b.go",
    src_a: indoc! {r#"
        package p
        func runA(xs []int) int {
            var idx int = 0
            for idx, _ = range xs { logTag("a") }
            return idx
        }
    "#},
    src_b: indoc! {r#"
        package p
        func runB(xs []int) int {
            var idx int = 0
            for idx, _ = range xs { logTag("b") }
            return idx
        }
    "#},
    start_marker: "for idx",
    end_marker: "    return idx",
})]
fn reassigned_free_inputs_reject_across_languages(#[case] case: ReassignCase) {
    let end_a = if case.lang == Language::Luau {
        case.src_a.len()
    } else {
        case.src_a.rfind(case.end_marker).expect("end a")
    };
    let end_b = if case.lang == Language::Luau {
        case.src_b.len()
    } else {
        case.src_b.rfind(case.end_marker).expect("end b")
    };
    let sites = vec![
        CloneSite {
            path: case.path_a.to_owned(),
            lang: case.lang,
            source: case.src_a.to_owned(),
            byte_start: case.src_a.find(case.start_marker).expect("start a"),
            byte_end: end_a,
            post_region_source: String::new(),
        },
        CloneSite {
            path: case.path_b.to_owned(),
            lang: case.lang,
            source: case.src_b.to_owned(),
            byte_start: case.src_b.find(case.start_marker).expect("start b"),
            byte_end: end_b,
            post_region_source: String::new(),
        },
    ];
    let outcome =
        plan_extract_refactor("helper", &sites, &[], &RefactorConfig::default()).expect("plan");
    assert!(
        !outcome.applicable && outcome.message.contains("mutated"),
        "expected mutated rejection for {:?}, got: {}",
        case.lang,
        outcome.message
    );
}

#[test]
fn rust_shared_ref_method_and_string_comment_literals_allow_extraction() {
    let src_a = indoc! {r#"
        pub fn run_a(config: &Config, count: usize) {
            /* count = 99; */
            let t = config.timeout();
            if t > 0 {
                log_fmt("count = {}", count, t, "a");
            }
        }
    "#};
    let src_b = indoc! {r#"
        pub fn run_b(config: &Config, count: usize) {
            /* count = 99; */
            let t = config.timeout();
            if t > 0 {
                log_fmt("count = {}", count, t, "b");
            }
        }
    "#};
    let sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: src_a.to_owned(),
            byte_start: src_a.find("/* count").expect("start a"),
            byte_end: src_a.rfind('}').expect("end a"),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: src_b.to_owned(),
            byte_start: src_b.find("/* count").expect("start b"),
            byte_end: src_b.rfind('}').expect("end b"),
            post_region_source: String::new(),
        },
    ];
    let outcome = plan_extract_refactor("log_timeout", &sites, &[], &RefactorConfig::default())
        .expect("plan shared ref");
    assert!(
        outcome.applicable,
        "shared &Config custom method and string/comment mention of count must extract: {}",
        outcome.message
    );
    let updated_a = outcome.edit_plan.expect("plan").files[0]
        .apply_to_str(src_a)
        .expect("apply a");
    assert!(
        updated_a.contains("pub fn log_timeout(config: &Config, count: usize, p0: &str)"),
        "expected &Config and usize params in: {updated_a}"
    );

    let idx_a = indoc! {r#"
        export function setA(cache: Record<string, number>, key: string) {
          cache[key] = 1;
          logTag(key, "a");
        }
    "#};
    let idx_b = indoc! {r#"
        export function setB(cache: Record<string, number>, key: string) {
          cache[key] = 1;
          logTag(key, "b");
        }
    "#};
    let idx_sites = vec![
        CloneSite {
            path: "src/a.ts".to_owned(),
            lang: Language::TypeScript,
            source: idx_a.to_owned(),
            byte_start: idx_a.find("cache[key]").expect("start a"),
            byte_end: idx_a.rfind('}').expect("end a"),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.ts".to_owned(),
            lang: Language::TypeScript,
            source: idx_b.to_owned(),
            byte_start: idx_b.find("cache[key]").expect("start b"),
            byte_end: idx_b.rfind('}').expect("end b"),
            post_region_source: String::new(),
        },
    ];
    let idx_outcome =
        plan_extract_refactor("writeCache", &idx_sites, &[], &RefactorConfig::default())
            .expect("plan index key read");
    assert!(
        idx_outcome.applicable,
        "index expression `cache[key] = 1` must keep `key` ReadOnly: {}",
        idx_outcome.message
    );

    let tsx_a = indoc! {r#"
        export function ViewA(count: number) {
          const item = <Badge count={count} />;
          logTag(item, "a");
        }
    "#};
    let tsx_b = indoc! {r#"
        export function ViewB(count: number) {
          const item = <Badge count={count} />;
          logTag(item, "b");
        }
    "#};
    let tsx_sites = vec![
        CloneSite {
            path: "src/a.tsx".to_owned(),
            lang: Language::Tsx,
            source: tsx_a.to_owned(),
            byte_start: tsx_a.find("const item").expect("start a"),
            byte_end: tsx_a.rfind('}').expect("end a"),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.tsx".to_owned(),
            lang: Language::Tsx,
            source: tsx_b.to_owned(),
            byte_start: tsx_b.find("const item").expect("start b"),
            byte_end: tsx_b.rfind('}').expect("end b"),
            post_region_source: String::new(),
        },
    ];
    let tsx_outcome =
        plan_extract_refactor("renderBadge", &tsx_sites, &[], &RefactorConfig::default())
            .expect("plan tsx prop");
    assert!(
        tsx_outcome.applicable,
        "JSX prop `<Badge count={{count}} />` must stay ReadOnly: {}",
        tsx_outcome.message
    );
}

#[test]
fn rust_mut_ref_borrow_of_shared_ref_and_struct_shorthand_shadow_reject() {
    let borrow_a = indoc! {r#"
        pub fn parse_a(raw: &[u8]) {
            let mut input: &[u8] = raw;
            read_header(&mut input);
            log_tag("a");
            use_tail(input);
        }
    "#};
    let borrow_b = indoc! {r#"
        pub fn parse_b(raw: &[u8]) {
            let mut input: &[u8] = raw;
            read_header(&mut input);
            log_tag("b");
            use_tail(input);
        }
    "#};
    let borrow_sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: borrow_a.to_owned(),
            byte_start: borrow_a.find("read_header").expect("start a"),
            byte_end: borrow_a.find("    use_tail").expect("end a"),
            post_region_source: borrow_a[borrow_a.find("    use_tail").expect("post a")..]
                .to_owned(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: borrow_b.to_owned(),
            byte_start: borrow_b.find("read_header").expect("start b"),
            byte_end: borrow_b.find("    use_tail").expect("end b"),
            post_region_source: borrow_b[borrow_b.find("    use_tail").expect("post b")..]
                .to_owned(),
        },
    ];
    let borrow_outcome =
        plan_extract_refactor("read_hdr", &borrow_sites, &[], &RefactorConfig::default())
            .expect("plan mut ref borrow");
    assert!(
        !borrow_outcome.applicable && borrow_outcome.message.contains("mutated"),
        "explicit `&mut input` on `mut input: &[u8]` must reject: {}",
        borrow_outcome.message
    );

    let short_a = indoc! {r#"
        pub fn f_a() {
            let x: String = load();
            let Config { x } = parse();
            if x > 0 { log_num(x); log_tag("a"); }
        }
    "#};
    let short_b = indoc! {r#"
        pub fn f_b() {
            let x: String = load();
            let Config { x } = parse();
            if x > 0 { log_num(x); log_tag("b"); }
        }
    "#};
    let short_sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: short_a.to_owned(),
            byte_start: short_a.find("if x").expect("start a"),
            byte_end: short_a.rfind('}').expect("end a"),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: short_b.to_owned(),
            byte_start: short_b.find("if x").expect("start b"),
            byte_end: short_b.rfind('}').expect("end b"),
            post_region_source: String::new(),
        },
    ];
    let short_outcome =
        plan_extract_refactor("log_x", &short_sites, &[], &RefactorConfig::default())
            .expect("plan shorthand shadow");
    assert!(
        !short_outcome.applicable,
        "struct shorthand `let Config {{ x }}` must clear stale `x: String` annotation"
    );
}

#[test]
fn rust_destructuring_let_clears_stale_annotation() {
    let src_a = indoc! {r#"
        pub fn f_a() {
            let x: String = load();
            let (x, _y) = split();
            if x > 0 { log_num(x); log_tag("a"); }
        }
    "#};
    let src_b = indoc! {r#"
        pub fn f_b() {
            let x: String = load();
            let (x, _y) = split();
            if x > 0 { log_num(x); log_tag("b"); }
        }
    "#};
    let sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: src_a.to_owned(),
            byte_start: src_a.find("if x").expect("start a"),
            byte_end: src_a.rfind('}').expect("end a"),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: src_b.to_owned(),
            byte_start: src_b.find("if x").expect("start b"),
            byte_end: src_b.rfind('}').expect("end b"),
            post_region_source: String::new(),
        },
    ];
    let outcome = plan_extract_refactor("log_x", &sites, &[], &RefactorConfig::default())
        .expect("plan destructuring");
    assert!(
        !outcome.applicable,
        "destructuring `let (x, _y)` must clear stale `x: String` annotation"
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
