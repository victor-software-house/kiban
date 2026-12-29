//! Edge tests for helper extraction.

use indoc::indoc;
use kiban_syntax::lang::Language;
use rstest::rstest;

use crate::refactor::{
    CloneSite, RefactorConfig, TypeOracle, plan_extract_refactor, plan_extract_refactor_with_oracle,
};

struct FixedOracle(&'static str);

impl TypeOracle for FixedOracle {
    fn resolve_type(
        &mut self,
        _lang: Language,
        _rel_path: &str,
        _source: &str,
        _byte_offset: usize,
    ) -> Option<String> {
        Some(self.0.to_owned())
    }
}

fn whole_site(lang: Language, path: &str, src: &str) -> CloneSite {
    CloneSite {
        path: path.to_owned(),
        lang,
        source: src.to_owned(),
        byte_start: 0,
        byte_end: src.len(),
        post_region_source: String::new(),
    }
}

fn body_until_brace(lang: Language, path: &str, src: &str, start_pat: &str) -> CloneSite {
    CloneSite {
        path: path.to_owned(),
        lang,
        source: src.to_owned(),
        byte_start: src.find(start_pat).expect("start pattern"),
        byte_end: src.rfind('}').expect("closing brace"),
        post_region_source: String::new(),
    }
}

fn span_inclusive(
    lang: Language,
    path: &str,
    src: &str,
    start_pat: &str,
    end_pat: &str,
) -> CloneSite {
    CloneSite {
        path: path.to_owned(),
        lang,
        source: src.to_owned(),
        byte_start: src.find(start_pat).expect("start pattern"),
        byte_end: src.find(end_pat).expect("end pattern") + end_pat.len(),
        post_region_source: String::new(),
    }
}

fn span_before_post(
    lang: Language,
    path: &str,
    src: &str,
    start_pat: &str,
    post_pat: &str,
) -> CloneSite {
    let post = src.find(post_pat).expect("post pattern");
    CloneSite {
        path: path.to_owned(),
        lang,
        source: src.to_owned(),
        byte_start: src.find(start_pat).expect("start pattern"),
        byte_end: post,
        post_region_source: src[post..].to_owned(),
    }
}

#[test]
fn keyword_adjacent_divergent_literal_inserts_separator_space() {
    let src_a = indoc! {r#"
        pub fn tag_a(raw: &str) -> usize {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                log_step("a");
            }
            return"auth".len();
        }
    "#};
    let src_b = indoc! {r#"
        pub fn tag_b(raw: &str) -> usize {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                log_step("b");
            }
            return"billing".len();
        }
    "#};
    let sites = vec![
        whole_site(Language::Rust, "src/a.rs", src_a),
        whole_site(Language::Rust, "src/b.rs", src_b),
    ];
    let outcome = plan_extract_refactor("pick_tag", &sites, &[], &RefactorConfig::default())
        .expect("plan keyword-adjacent literal");
    assert!(outcome.applicable, "must extract: {}", outcome.message);
    let plan = outcome.edit_plan.expect("edit plan");
    let updated_a = plan.files[0].apply_to_str(src_a).expect("apply a");
    let expected_a = indoc! {r#"
        pub fn tag_a(raw: &str) -> usize {
            pick_tag(raw, "a", "auth")
        }

        pub fn pick_tag(raw: &str, p0: &str, p1: &str) -> usize {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                log_step(p0);
            }
            return p1.len();
        }
    "#};
    assert_eq!(updated_a, expected_a);
}

#[test]
fn mutated_divergent_identifier_is_rejected_even_with_oracle() {
    let src_a = indoc! {"
        pub fn run_a(v: i64) {
            let mut total: i64 = 0;
            total += v;
            log_val(v);
            use_num(total);
        }
    "};
    let src_b = indoc! {"
        pub fn run_b(v: i64) {
            let mut sum: i64 = 0;
            sum += v;
            log_val(v);
            use_num(sum);
        }
    "};
    let sites = vec![
        span_before_post(
            Language::Rust,
            "src/a.rs",
            src_a,
            "total += v",
            "    use_num",
        ),
        span_before_post(Language::Rust, "src/b.rs", src_b, "sum += v", "    use_num"),
    ];
    let mut oracle = FixedOracle("i64");
    let outcome = plan_extract_refactor_with_oracle(
        "accum",
        &sites,
        &[],
        &RefactorConfig::default(),
        Some(&mut oracle),
    )
    .expect("plan mutated divergent ident");
    assert!(
        !outcome.applicable && outcome.message.contains("mutated"),
        "mutated divergent ident must reject: {}",
        outcome.message
    );
}

#[test]
fn go_value_struct_write_rejects_and_pointer_write_extracts() {
    let val_a = indoc! {r#"
        package p
        func runA(cfg Config) {
            cfg.Count = 1
            logTag("a")
        }
    "#};
    let val_b = indoc! {r#"
        package p
        func runB(cfg Config) {
            cfg.Count = 1
            logTag("b")
        }
    "#};
    let val_sites = vec![
        body_until_brace(Language::Go, "a.go", val_a, "cfg.Count"),
        body_until_brace(Language::Go, "b.go", val_b, "cfg.Count"),
    ];
    let val_outcome = plan_extract_refactor("bumpCfg", &val_sites, &[], &RefactorConfig::default())
        .expect("plan go value struct write");
    assert!(
        !val_outcome.applicable && val_outcome.message.contains("mutated"),
        "Go value struct field write must reject: {}",
        val_outcome.message
    );

    let ptr_a = indoc! {r#"
        package p
        func runA(cfg *Config) {
            cfg.Count++
            logTag("a")
        }
    "#};
    let ptr_b = indoc! {r#"
        package p
        func runB(cfg *Config) {
            cfg.Count++
            logTag("b")
        }
    "#};
    let ptr_sites = vec![
        body_until_brace(Language::Go, "a.go", ptr_a, "cfg.Count"),
        body_until_brace(Language::Go, "b.go", ptr_b, "cfg.Count"),
    ];
    let ptr_outcome = plan_extract_refactor("bumpPtr", &ptr_sites, &[], &RefactorConfig::default())
        .expect("plan go pointer write");
    assert!(
        ptr_outcome.applicable,
        "Go pointer field write must stay extractable: {}",
        ptr_outcome.message
    );
}

#[test]
fn generic_result_error_type_blocks_try_wrapper_extraction() {
    let gen_a = indoc! {r#"
        pub fn load_a<E: From<std::io::Error>>(path: &str) -> Result<i64, E> {
            let raw = read_file(path)?;
            let count: i64 = parse_num(&raw, "a");
            Ok(count)
        }
    "#};
    let gen_b = indoc! {r#"
        pub fn load_b<E: From<std::io::Error>>(path: &str) -> Result<i64, E> {
            let raw = read_file(path)?;
            let count: i64 = parse_num(&raw, "b");
            Ok(count)
        }
    "#};
    let sites = vec![
        span_before_post(
            Language::Rust,
            "src/a.rs",
            gen_a,
            "let raw",
            "    Ok(count)",
        ),
        span_before_post(
            Language::Rust,
            "src/b.rs",
            gen_b,
            "let raw",
            "    Ok(count)",
        ),
    ];
    let outcome = plan_extract_refactor("load_num", &sites, &[], &RefactorConfig::default())
        .expect("plan generic result");
    assert!(
        !outcome.applicable,
        "generic `Result<i64, E>` must not synthesize non-generic helper: {}",
        outcome.message
    );
}

#[rstest]
#[case::write_macro_immutable_string(
    indoc! {r#"
        pub fn fmt_a(buf: String) {
            write!(buf, "a");
            log_done("a");
        }
    "#},
    indoc! {r#"
        pub fn fmt_b(buf: String) {
            write!(buf, "b");
            log_done("b");
        }
    "#},
    "write!",
)]
#[case::macro_mut_method_call(
    indoc! {r#"
        pub fn pop_a(mut items: Vec<i64>) {
            assert!(items.pop().is_some());
            log_tag("a");
        }
    "#},
    indoc! {r#"
        pub fn pop_b(mut items: Vec<i64>) {
            assert!(items.pop().is_some());
            log_tag("b");
        }
    "#},
    "assert!",
)]
#[case::macro_field_turbofish_chain(
    indoc! {r#"
        pub fn ch_a(mut state: State) {
            assert!(state.items.drain::<Vec<i64>>().is_some());
            log_tag("a");
        }
    "#},
    indoc! {r#"
        pub fn ch_b(mut state: State) {
            assert!(state.items.drain::<Vec<i64>>().is_some());
            log_tag("b");
        }
    "#},
    "assert!",
)]
#[case::macro_nested_tuple_float_literal_chain(
    indoc! {r#"
        pub fn tup_a(mut pair: (i64, (i64, Vec<i64>))) {
            assert!(pair.1.1.pop().is_some());
            log_tag("a");
        }
    "#},
    indoc! {r#"
        pub fn tup_b(mut pair: (i64, (i64, Vec<i64>))) {
            assert!(pair.1.1.pop().is_some());
            log_tag("b");
        }
    "#},
    "assert!",
)]
#[case::macro_compound_assign_on_field(
    indoc! {r#"
        pub fn inc_a(mut user: User) {
            dbg!(user.id += 1);
            log_tag("a");
        }
    "#},
    indoc! {r#"
        pub fn inc_b(mut user: User) {
            dbg!(user.id += 1);
            log_tag("b");
        }
    "#},
    "dbg!",
)]
#[case::macro_dbg_field_assign(
    indoc! {r#"
        pub fn dbg_a(mut user: User) {
            dbg!(user.id = 5);
            log_tag("a");
        }
    "#},
    indoc! {r#"
        pub fn dbg_b(mut user: User) {
            dbg!(user.id = 5);
            log_tag("b");
        }
    "#},
    "dbg!",
)]
#[case::macro_index_assign(
    indoc! {r#"
        pub fn idx_a(mut items: Vec<i64>) {
            dbg!(items[0] = 5);
            log_tag("a");
        }
    "#},
    indoc! {r#"
        pub fn idx_b(mut items: Vec<i64>) {
            dbg!(items[0] = 5);
            log_tag("b");
        }
    "#},
    "dbg!",
)]
fn rust_macro_mutations_reject_extraction(
    #[case] src_a: &str,
    #[case] src_b: &str,
    #[case] start_pat: &str,
) {
    let sites = vec![
        body_until_brace(Language::Rust, "src/a.rs", src_a, start_pat),
        body_until_brace(Language::Rust, "src/b.rs", src_b, start_pat),
    ];
    let outcome = plan_extract_refactor("helper_fn", &sites, &[], &RefactorConfig::default())
        .expect("plan rust macro mutation");
    assert!(
        !outcome.applicable && outcome.message.contains("mutated"),
        "macro mutation must reject: {}",
        outcome.message
    );
}

#[rstest]
#[case::named_format_arg(
    indoc! {r#"
        pub fn fmt_a(total: i64) -> String {
            let s = format!("{total}", total = total);
            log_tag("a");
            s
        }
    "#},
    indoc! {r#"
        pub fn fmt_b(total: i64) -> String {
            let s = format!("{total}", total = total);
            log_tag("b");
            s
        }
    "#},
)]
#[case::tracing_dotted_named_arg(
    indoc! {r#"
        pub fn log_a(user: &User) {
            info!(user.id = 5, "a");
            log_tag("a");
        }
    "#},
    indoc! {r#"
        pub fn log_b(user: &User) {
            info!(user.id = 5, "b");
            log_tag("b");
        }
    "#},
)]
fn rust_macro_named_args_stay_extractable(#[case] src_a: &str, #[case] src_b: &str) {
    let sites = vec![
        whole_site(Language::Rust, "src/a.rs", src_a),
        whole_site(Language::Rust, "src/b.rs", src_b),
    ];
    let outcome = plan_extract_refactor("fmt_named", &sites, &[], &RefactorConfig::default())
        .expect("plan named macro arg");
    assert!(
        outcome.applicable,
        "named macro arg must stay extractable: {}",
        outcome.message
    );
}

#[rstest]
#[case::rust_nested_let_shadow(
    Language::Rust,
    indoc! {r#"
        pub fn nested_a(ready: bool) {
            let x: i64 = 1;
            if ready {
                let x = load_name();
                log_it(x);
                log_tag("a");
            }
        }
    "#},
    indoc! {r#"
        pub fn nested_b(ready: bool) {
            let x: i64 = 1;
            if ready {
                let x = load_name();
                log_it(x);
                log_tag("b");
            }
        }
    "#},
    "log_it",
    r#"log_tag("a");"#,
    r#"log_tag("b");"#,
)]
#[case::go_type_switch_shadow(
    Language::Go,
    indoc! {r#"
        package p
        func runA(x any) {
            switch x := x.(type) {
            case *Config:
                logName(x.Name)
                logTag("a")
            }
        }
    "#},
    indoc! {r#"
        package p
        func runB(x any) {
            switch x := x.(type) {
            case *Config:
                logName(x.Name)
                logTag("b")
            }
        }
    "#},
    "logName",
    r#"logTag("a")"#,
    r#"logTag("b")"#,
)]
#[case::go_func_literal_named_result_shadow(
    Language::Go,
    indoc! {r#"
        package p
        func runA(x any) {
            _ = func() (x *Config) {
                logName(x.Name)
                logTag("a")
                return x
            }
        }
    "#},
    indoc! {r#"
        package p
        func runB(x any) {
            _ = func() (x *Config) {
                logName(x.Name)
                logTag("b")
                return x
            }
        }
    "#},
    "logName",
    r#"logTag("a")"#,
    r#"logTag("b")"#,
)]
#[case::go_select_receive_shadow(
    Language::Go,
    indoc! {r#"
        package p
        func runA(x any, ch chan *Config) {
            select {
            case x := <-ch:
                logName(x.Name)
                logTag("a")
            }
        }
    "#},
    indoc! {r#"
        package p
        func runB(x any, ch chan *Config) {
            select {
            case x := <-ch:
                logName(x.Name)
                logTag("b")
            }
        }
    "#},
    "logName",
    r#"logTag("a")"#,
    r#"logTag("b")"#,
)]
fn nested_header_shadows_clear_outer_binding(
    #[case] lang: Language,
    #[case] src_a: &str,
    #[case] src_b: &str,
    #[case] start_pat: &str,
    #[case] end_a: &str,
    #[case] end_b: &str,
) {
    let (path_a, path_b) =
        if lang == Language::Go { ("a.go", "b.go") } else { ("src/a.rs", "src/b.rs") };
    let sites = vec![
        span_inclusive(lang, path_a, src_a, start_pat, end_a),
        span_inclusive(lang, path_b, src_b, start_pat, end_b),
    ];
    let outcome = plan_extract_refactor("log_shadow", &sites, &[], &RefactorConfig::default())
        .expect("plan nested header shadow");
    assert!(
        !outcome.applicable,
        "nested shadow must clear outer type: {}",
        outcome.message
    );
}

#[rstest]
#[case::named_match_arm_guard(
    indoc! {r#"
        pub fn check_a(val: Option<i64>, limit: i64) {
            match val {
                Some(v) if v > limit => {
                    log_num(limit);
                    log_tag("a");
                }
                _ => {}
            }
        }
    "#},
    indoc! {r#"
        pub fn check_b(val: Option<i64>, limit: i64) {
            match val {
                Some(v) if v > limit => {
                    log_num(limit);
                    log_tag("b");
                }
                _ => {}
            }
        }
    "#},
)]
#[case::wildcard_match_arm_guard(
    indoc! {r#"
        pub fn f_a(n: i64, limit: i64) {
            match n {
                _ if n > limit => {
                    log_num(limit);
                    log_tag("a");
                }
                _ => {}
            }
        }
    "#},
    indoc! {r#"
        pub fn f_b(n: i64, limit: i64) {
            match n {
                _ if n > limit => {
                    log_num(limit);
                    log_tag("b");
                }
                _ => {}
            }
        }
    "#},
)]
fn rust_match_arm_guards_preserve_outer_captures(#[case] src_a: &str, #[case] src_b: &str) {
    let sites = vec![
        span_inclusive(
            Language::Rust,
            "src/a.rs",
            src_a,
            "log_num",
            r#"log_tag("a");"#,
        ),
        span_inclusive(
            Language::Rust,
            "src/b.rs",
            src_b,
            "log_num",
            r#"log_tag("b");"#,
        ),
    ];
    let outcome = plan_extract_refactor("log_limit", &sites, &[], &RefactorConfig::default())
        .expect("plan match arm guard");
    assert!(
        outcome.applicable,
        "match arm guard must preserve outer `limit: i64`: {}",
        outcome.message
    );
}

#[rstest]
#[case::dbg_plain_assign(
    indoc! {r#"
        pub fn f_a(mut total: i32) -> i32 {
            dbg!(total = 5);
            emit_tag("a");
            total
        }
    "#},
    indoc! {r#"
        pub fn f_b(mut total: i32) -> i32 {
            dbg!(total = 5);
            emit_tag("b");
            total
        }
    "#},
    "dbg!(total = 5);",
    true
)]
#[case::nested_println_assign(
    indoc! {r#"
        pub fn f_a(mut total: i32) -> i32 {
            println!("v", (total = 5));
            emit_tag("a");
            total
        }
    "#},
    indoc! {r#"
        pub fn f_b(mut total: i32) -> i32 {
            println!("v", (total = 5));
            emit_tag("b");
            total
        }
    "#},
    r#"println!("v", (total = 5));"#,
    true
)]
#[case::println_named_format_arg(
    indoc! {r#"
        pub fn f_a(total: i32) -> i32 {
            println!("{total}", total = 5);
            emit_tag("a");
            total
        }
    "#},
    indoc! {r#"
        pub fn f_b(total: i32) -> i32 {
            println!("{total}", total = 5);
            emit_tag("b");
            total
        }
    "#},
    r#"println!("{total}", total = 5);"#,
    false
)]
fn rust_macro_plain_named_args_distinguish_format_from_assignments(
    #[case] src_a: &str,
    #[case] src_b: &str,
    #[case] start_pat: &str,
    #[case] expects_rejected: bool,
) {
    let sites = vec![
        span_inclusive(
            Language::Rust,
            "src/a.rs",
            src_a,
            start_pat,
            r#"emit_tag("a");"#,
        ),
        span_inclusive(
            Language::Rust,
            "src/b.rs",
            src_b,
            start_pat,
            r#"emit_tag("b");"#,
        ),
    ];
    let outcome = plan_extract_refactor("run_macro", &sites, &[], &RefactorConfig::default())
        .expect("plan macro");
    assert_eq!(
        !outcome.applicable, expects_rejected,
        "msg={}",
        outcome.message
    );
}
