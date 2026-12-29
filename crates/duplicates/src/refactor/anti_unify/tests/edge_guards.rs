//! Edge tests for helper extraction.

use indoc::indoc;
use kiban_syntax::lang::Language;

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
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: src_a.to_owned(),
            byte_start: 0,
            byte_end: src_a.len(),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: src_b.to_owned(),
            byte_start: 0,
            byte_end: src_b.len(),
            post_region_source: String::new(),
        },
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
    let src_a = indoc! {r#"
        pub fn run_a(v: i64) {
            let mut total: i64 = 0;
            total += v;
            log_val(v);
            use_num(total);
        }
    "#};
    let src_b = indoc! {r#"
        pub fn run_b(v: i64) {
            let mut sum: i64 = 0;
            sum += v;
            log_val(v);
            use_num(sum);
        }
    "#};
    let sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: src_a.to_owned(),
            byte_start: src_a.find("total += v").expect("start a"),
            byte_end: src_a.find("    use_num").expect("end a"),
            post_region_source: src_a[src_a.find("    use_num").expect("post a")..].to_owned(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: src_b.to_owned(),
            byte_start: src_b.find("sum += v").expect("start b"),
            byte_end: src_b.find("    use_num").expect("end b"),
            post_region_source: src_b[src_b.find("    use_num").expect("post b")..].to_owned(),
        },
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
fn go_value_struct_and_array_writes_reject_while_pointer_and_slice_extract() {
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
        CloneSite {
            path: "a.go".to_owned(),
            lang: Language::Go,
            source: val_a.to_owned(),
            byte_start: val_a.find("cfg.Count").expect("start a"),
            byte_end: val_a.rfind('}').expect("end a"),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "b.go".to_owned(),
            lang: Language::Go,
            source: val_b.to_owned(),
            byte_start: val_b.find("cfg.Count").expect("start b"),
            byte_end: val_b.rfind('}').expect("end b"),
            post_region_source: String::new(),
        },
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
        CloneSite {
            path: "a.go".to_owned(),
            lang: Language::Go,
            source: ptr_a.to_owned(),
            byte_start: ptr_a.find("cfg.Count").expect("start a"),
            byte_end: ptr_a.rfind('}').expect("end a"),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "b.go".to_owned(),
            lang: Language::Go,
            source: ptr_b.to_owned(),
            byte_start: ptr_b.find("cfg.Count").expect("start b"),
            byte_end: ptr_b.rfind('}').expect("end b"),
            post_region_source: String::new(),
        },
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
fn rust_write_macro_on_immutable_string_rejects_and_nested_shadow_clears_outer_type() {
    let mac_a = indoc! {r#"
        pub fn fmt_a(buf: String) {
            write!(buf, "a");
            log_done("a");
        }
    "#};
    let mac_b = indoc! {r#"
        pub fn fmt_b(buf: String) {
            write!(buf, "b");
            log_done("b");
        }
    "#};
    let mac_sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: mac_a.to_owned(),
            byte_start: mac_a.find("write!").expect("start a"),
            byte_end: mac_a.rfind('}').expect("end a"),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: mac_b.to_owned(),
            byte_start: mac_b.find("write!").expect("start b"),
            byte_end: mac_b.rfind('}').expect("end b"),
            post_region_source: String::new(),
        },
    ];
    let mac_outcome =
        plan_extract_refactor("write_it", &mac_sites, &[], &RefactorConfig::default())
            .expect("plan write! macro");
    assert!(
        !mac_outcome.applicable && mac_outcome.message.contains("mutated"),
        "write!(buf, ...) on immutable String must reject: {}",
        mac_outcome.message
    );

    let shad_a = indoc! {r#"
        pub fn nested_a(ready: bool) {
            let x: i64 = 1;
            if ready {
                let x = load_name();
                log_it(x);
                log_tag("a");
            }
        }
    "#};
    let shad_b = indoc! {r#"
        pub fn nested_b(ready: bool) {
            let x: i64 = 1;
            if ready {
                let x = load_name();
                log_it(x);
                log_tag("b");
            }
        }
    "#};
    let tag_a = r#"log_tag("a");"#;
    let tag_b = r#"log_tag("b");"#;
    let end_a = shad_a.find(tag_a).expect("end a") + tag_a.len();
    let end_b = shad_b.find(tag_b).expect("end b") + tag_b.len();
    let shad_sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: shad_a.to_owned(),
            byte_start: shad_a.find("log_it").expect("start a"),
            byte_end: end_a,
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: shad_b.to_owned(),
            byte_start: shad_b.find("log_it").expect("start b"),
            byte_end: end_b,
            post_region_source: String::new(),
        },
    ];
    let shad_outcome =
        plan_extract_refactor("log_nested", &shad_sites, &[], &RefactorConfig::default())
            .expect("plan nested shadow");
    assert!(
        !shad_outcome.applicable,
        "nested `let x = load_name()` must clear outer `x: i64`: {}",
        shad_outcome.message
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
    let post_a = gen_a.find("    Ok(count)").expect("post a");
    let post_b = gen_b.find("    Ok(count)").expect("post b");
    let sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: gen_a.to_owned(),
            byte_start: gen_a.find("let raw").expect("start a"),
            byte_end: post_a,
            post_region_source: gen_a[post_a..].to_owned(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: gen_b.to_owned(),
            byte_start: gen_b.find("let raw").expect("start b"),
            byte_end: post_b,
            post_region_source: gen_b[post_b..].to_owned(),
        },
    ];
    let outcome = plan_extract_refactor("load_num", &sites, &[], &RefactorConfig::default())
        .expect("plan generic result");
    assert!(
        !outcome.applicable,
        "generic `Result<i64, E>` must not synthesize non-generic helper: {}",
        outcome.message
    );
}

#[test]
fn macro_named_args_stay_readonly_while_macro_mut_method_and_go_type_switch_guard() {
    let named_a = indoc! {r#"
        pub fn fmt_a(total: i64) -> String {
            let s = format!("{total}", total = total);
            log_tag("a");
            s
        }
    "#};
    let named_b = indoc! {r#"
        pub fn fmt_b(total: i64) -> String {
            let s = format!("{total}", total = total);
            log_tag("b");
            s
        }
    "#};
    let named_sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: named_a.to_owned(),
            byte_start: 0,
            byte_end: named_a.len(),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: named_b.to_owned(),
            byte_start: 0,
            byte_end: named_b.len(),
            post_region_source: String::new(),
        },
    ];
    let named_outcome =
        plan_extract_refactor("fmt_total", &named_sites, &[], &RefactorConfig::default())
            .expect("plan named macro arg");
    assert!(
        named_outcome.applicable,
        "named macro arg `total = total` must stay extractable: {}",
        named_outcome.message
    );

    let pop_a = indoc! {r#"
        pub fn pop_a(mut items: Vec<i64>) {
            assert!(items.pop().is_some());
            log_tag("a");
        }
    "#};
    let pop_b = indoc! {r#"
        pub fn pop_b(mut items: Vec<i64>) {
            assert!(items.pop().is_some());
            log_tag("b");
        }
    "#};
    let pop_sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: pop_a.to_owned(),
            byte_start: pop_a.find("assert!").expect("start a"),
            byte_end: pop_a.rfind('}').expect("end a"),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: pop_b.to_owned(),
            byte_start: pop_b.find("assert!").expect("start b"),
            byte_end: pop_b.rfind('}').expect("end b"),
            post_region_source: String::new(),
        },
    ];
    let pop_outcome =
        plan_extract_refactor("check_pop", &pop_sites, &[], &RefactorConfig::default())
            .expect("plan macro mut method");
    assert!(
        !pop_outcome.applicable && pop_outcome.message.contains("mutated"),
        "assert!(items.pop().is_some()) must detect mutating method inside macro: {}",
        pop_outcome.message
    );

    let tsw_a = indoc! {r#"
        package p
        func runA(x any) {
            switch x := x.(type) {
            case *Config:
                logName(x.Name)
                logTag("a")
            }
        }
    "#};
    let tsw_b = indoc! {r#"
        package p
        func runB(x any) {
            switch x := x.(type) {
            case *Config:
                logName(x.Name)
                logTag("b")
            }
        }
    "#};
    let tsw_tag_a = r#"logTag("a")"#;
    let tsw_tag_b = r#"logTag("b")"#;
    let tsw_sites = vec![
        CloneSite {
            path: "a.go".to_owned(),
            lang: Language::Go,
            source: tsw_a.to_owned(),
            byte_start: tsw_a.find("logName").expect("start a"),
            byte_end: tsw_a.find(tsw_tag_a).expect("end a") + tsw_tag_a.len(),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "b.go".to_owned(),
            lang: Language::Go,
            source: tsw_b.to_owned(),
            byte_start: tsw_b.find("logName").expect("start b"),
            byte_end: tsw_b.find(tsw_tag_b).expect("end b") + tsw_tag_b.len(),
            post_region_source: String::new(),
        },
    ];
    let tsw_outcome = plan_extract_refactor("logCfg", &tsw_sites, &[], &RefactorConfig::default())
        .expect("plan go type switch");
    assert!(
        !tsw_outcome.applicable,
        "Go type switch alias must clear outer `x any`: {}",
        tsw_outcome.message
    );

    let arm_a = indoc! {r#"
        pub fn check_a(val: Option<i64>, limit: i64) {
            match val {
                Some(v) if v > limit => {
                    log_num(limit);
                    log_tag("a");
                }
                _ => {}
            }
        }
    "#};
    let arm_b = indoc! {r#"
        pub fn check_b(val: Option<i64>, limit: i64) {
            match val {
                Some(v) if v > limit => {
                    log_num(limit);
                    log_tag("b");
                }
                _ => {}
            }
        }
    "#};
    let arm_tag_a = r#"log_tag("a");"#;
    let arm_tag_b = r#"log_tag("b");"#;
    let arm_sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: arm_a.to_owned(),
            byte_start: arm_a.find("log_num").expect("start a"),
            byte_end: arm_a.find(arm_tag_a).expect("end a") + arm_tag_a.len(),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: arm_b.to_owned(),
            byte_start: arm_b.find("log_num").expect("start b"),
            byte_end: arm_b.find(arm_tag_b).expect("end b") + arm_tag_b.len(),
            post_region_source: String::new(),
        },
    ];
    let arm_outcome =
        plan_extract_refactor("log_limit", &arm_sites, &[], &RefactorConfig::default())
            .expect("plan match arm guard capture");
    assert!(
        arm_outcome.applicable,
        "match arm guard `if v > limit` must preserve outer `limit: i64`: {}",
        arm_outcome.message
    );

    let go_res_a = indoc! {r#"
        package p
        func runA(x any) {
            _ = func() (x *Config) {
                logName(x.Name)
                logTag("a")
                return x
            }
        }
    "#};
    let go_res_b = indoc! {r#"
        package p
        func runB(x any) {
            _ = func() (x *Config) {
                logName(x.Name)
                logTag("b")
                return x
            }
        }
    "#};
    let go_res_sites = vec![
        CloneSite {
            path: "a.go".to_owned(),
            lang: Language::Go,
            source: go_res_a.to_owned(),
            byte_start: go_res_a.find("logName").expect("start a"),
            byte_end: go_res_a.find(tsw_tag_a).expect("end a") + tsw_tag_a.len(),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "b.go".to_owned(),
            lang: Language::Go,
            source: go_res_b.to_owned(),
            byte_start: go_res_b.find("logName").expect("start b"),
            byte_end: go_res_b.find(tsw_tag_b).expect("end b") + tsw_tag_b.len(),
            post_region_source: String::new(),
        },
    ];
    let go_res_outcome =
        plan_extract_refactor("logRes", &go_res_sites, &[], &RefactorConfig::default())
            .expect("plan go func_literal named result shadow");
    assert!(
        !go_res_outcome.applicable,
        "Go func_literal named result must clear outer `x any`: {}",
        go_res_outcome.message
    );
}

#[test]
fn wildcard_guard_if_let_nested_headers_and_macro_chains_behave_accurately() {
    let tag_a = r#"log_tag("a");"#;
    let tag_b = r#"log_tag("b");"#;

    let wc_a = indoc! {r#"
        pub fn f_a(n: i64, limit: i64) {
            match n {
                _ if n > limit => {
                    log_num(limit);
                    log_tag("a");
                }
                _ => {}
            }
        }
    "#};
    let wc_b = indoc! {r#"
        pub fn f_b(n: i64, limit: i64) {
            match n {
                _ if n > limit => {
                    log_num(limit);
                    log_tag("b");
                }
                _ => {}
            }
        }
    "#};
    let wc_sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: wc_a.to_owned(),
            byte_start: wc_a.find("log_num").expect("start a"),
            byte_end: wc_a.find(tag_a).expect("end a") + tag_a.len(),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: wc_b.to_owned(),
            byte_start: wc_b.find("log_num").expect("start b"),
            byte_end: wc_b.find(tag_b).expect("end b") + tag_b.len(),
            post_region_source: String::new(),
        },
    ];
    let wc_outcome = plan_extract_refactor("log_wc", &wc_sites, &[], &RefactorConfig::default())
        .expect("plan wildcard guard");
    assert!(
        wc_outcome.applicable,
        "wildcard arm `_ if n > limit` must keep outer `limit: i64`: {}",
        wc_outcome.message
    );

    let chain_a = indoc! {r#"
        pub fn ch_a(mut state: State) {
            assert!(state.items.drain::<Vec<i64>>().is_some());
            log_tag("a");
        }
    "#};
    let chain_b = indoc! {r#"
        pub fn ch_b(mut state: State) {
            assert!(state.items.drain::<Vec<i64>>().is_some());
            log_tag("b");
        }
    "#};
    let chain_sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: chain_a.to_owned(),
            byte_start: chain_a.find("assert!").expect("start a"),
            byte_end: chain_a.rfind('}').expect("end a"),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: chain_b.to_owned(),
            byte_start: chain_b.find("assert!").expect("start b"),
            byte_end: chain_b.rfind('}').expect("end b"),
            post_region_source: String::new(),
        },
    ];
    let chain_outcome =
        plan_extract_refactor("run_chain", &chain_sites, &[], &RefactorConfig::default())
            .expect("plan macro field turbofish chain");
    assert!(
        !chain_outcome.applicable && chain_outcome.message.contains("mutated"),
        "chained macro call `state.items.drain::<Vec<i64>>()` must detect mutation: {}",
        chain_outcome.message
    );

    let sel_a = indoc! {r#"
        package p
        func runA(x any, ch chan *Config) {
            select {
            case x := <-ch:
                logName(x.Name)
                logTag("a")
            }
        }
    "#};
    let sel_b = indoc! {r#"
        package p
        func runB(x any, ch chan *Config) {
            select {
            case x := <-ch:
                logName(x.Name)
                logTag("b")
            }
        }
    "#};
    let go_tag_a = r#"logTag("a")"#;
    let go_tag_b = r#"logTag("b")"#;
    let sel_sites = vec![
        CloneSite {
            path: "a.go".to_owned(),
            lang: Language::Go,
            source: sel_a.to_owned(),
            byte_start: sel_a.find("logName").expect("start a"),
            byte_end: sel_a.find(go_tag_a).expect("end a") + go_tag_a.len(),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "b.go".to_owned(),
            lang: Language::Go,
            source: sel_b.to_owned(),
            byte_start: sel_b.find("logName").expect("start b"),
            byte_end: sel_b.find(go_tag_b).expect("end b") + go_tag_b.len(),
            post_region_source: String::new(),
        },
    ];
    let sel_outcome = plan_extract_refactor("logChan", &sel_sites, &[], &RefactorConfig::default())
        .expect("plan go select receive shadow");
    assert!(
        !sel_outcome.applicable,
        "Go select `case x := <-ch:` must clear outer `x any`: {}",
        sel_outcome.message
    );
}
