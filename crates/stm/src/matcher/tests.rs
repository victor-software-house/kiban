use std::collections::BTreeMap;
use std::thread;

use kiban_syntax::Parser;
use kiban_syntax::lang::Language;

use super::{eval_luau_predicate, find_matches, find_matches_with_hooks};
use crate::config::{StmConfig, VariadicBounds};
use crate::template::compile_template;

fn parse(lang: Language, src: &str) -> kiban_syntax::Tree {
    let mut parser = Parser::new();
    parser.set_language(&lang.grammar()).expect("grammar");
    parser.parse(src, None).expect("parse")
}

#[test]
fn repeated_slot_enforces_equality_and_wildcard_ignores_diff() {
    let cfg = StmConfig::default();
    let eq_tpl = compile_template(Language::Rust, "$X == $X", &cfg, &[]).expect("compile");
    let src = "fn f() -> bool { (foo() == foo()) && (foo() == bar()) }";
    let tree = parse(Language::Rust, src);
    let report = find_matches(&eq_tpl, &tree, src, &cfg);
    assert_eq!(report.matches.len(), 1, "only foo() == foo() matches");
    let first = report.matches.first().expect("match present");
    assert_eq!(
        first.captures.get("X").map(|c| c.text.as_str()),
        Some("foo()"),
        "X captured foo()"
    );

    let wild_tpl = compile_template(Language::Rust, "$X == $_", &cfg, &[]).expect("wild");
    let wild_report = find_matches(&wild_tpl, &tree, src, &cfg);
    assert_eq!(
        wild_report.matches.len(),
        2,
        "wildcard matches both comparisons"
    );
}

#[test]
fn variadic_list_slot_luau_predicate_and_sandbox_guards() {
    let cfg = StmConfig::default();
    let tpl = compile_template(Language::Rust, "call($$$ARGS)", &cfg, &[]).expect("compile");
    let src = "fn f() { call(); call(1); call(1, 2); call(1, 2, 3); }";
    let tree = parse(Language::Rust, src);

    let report = find_matches_with_hooks(&tpl, &tree, src, &cfg, Some("#captures.ARGS >= 2"))
        .expect("run luau hook");
    assert_eq!(
        report.matches.len(),
        2,
        "only calls with >= 2 args pass Luau where_fn"
    );

    // Multi-line check works.
    let multi = find_matches_with_hooks(
        &tpl,
        &tree,
        src,
        &cfg,
        Some("local n = #captures.ARGS; return n >= 2"),
    )
    .expect("run multi-line luau hook");
    assert_eq!(multi.matches.len(), 2, "multi-line check filters");

    // Expressions containing `"return"` in a string literal still compile as
    // expressions.
    let lit_expr = find_matches_with_hooks(
        &tpl,
        &tree,
        src,
        &cfg,
        Some(r#"captures.ARGS[1] ~= "return""#),
    )
    .expect("run expression with return literal");
    assert_eq!(
        lit_expr.matches.len(),
        4,
        "expression with return literal compiles cleanly"
    );

    // Per-match environment prevents globals written by one match from leaking
    // to the next.
    let isolated = find_matches_with_hooks(
        &tpl,
        &tree,
        src,
        &cfg,
        Some("seen = (seen or 0) + 1; return seen == 1"),
    )
    .expect("run stateful predicate");
    assert_eq!(
        isolated.matches.len(),
        4,
        "each match evaluates in an isolated environment"
    );

    // Blocked I/O fails in sandbox.
    let io_err = eval_luau_predicate("io.open('/etc/passwd')", &BTreeMap::new(), 10);
    assert!(io_err.is_err(), "io global must stay blocked");

    // Infinite loop hits the CPU cap.
    let timeout = eval_luau_predicate("while true do end return true", &BTreeMap::new(), 10)
        .expect_err("loop must hit CPU cap");
    assert!(
        timeout.to_string().contains("CPU timeout exceeded"),
        "expected timeout error, got: {timeout}"
    );

    // Huge string hits the RAM cap.
    let oom = eval_luau_predicate(
        "local s = string.rep('x', 33554432); return #s > 0",
        &BTreeMap::new(),
        100,
    );
    assert!(oom.is_err(), "huge string must hit RAM cap");

    // Backtrack cap sets budget_exceeded cleanly without hanging.
    let tight_cfg = StmConfig {
        max_backtrack_steps: 2,
        ..StmConfig::default()
    };
    let bounded = compile_template(
        Language::Rust,
        "call($$$A, $$$B)",
        &tight_cfg,
        &[(
            "A".to_owned(),
            VariadicBounds {
                min_occurs: 0,
                max_occurs: None,
                greedy: false,
            },
        )],
    )
    .expect("compile bounded");
    let tight_report = find_matches(&bounded, &tree, src, &tight_cfg);
    assert!(
        tight_report.backtrack_budget_exceeded,
        "tight backtrack cap reports budget_exceeded"
    );
}

#[test]
fn pooled_matcher_matches_consistently_across_threads() {
    let cfg = StmConfig::default();
    let tpl = compile_template(Language::Rust, "double($X)", &cfg, &[]).expect("compile");
    let src = "fn f(a: i32, b: i32) -> i32 { double(a + b) + double(a) }";

    let single = find_matches(&tpl, &parse(Language::Rust, src), src, &cfg);
    let parallel: Vec<usize> = thread::scope(|scope| {
        let mut handles = Vec::with_capacity(8);
        for _ in 0..8 {
            handles.push(scope.spawn(|| {
                let tree = parse(Language::Rust, src);
                find_matches(&tpl, &tree, src, &cfg).matches.len()
            }));
        }
        handles
            .into_iter()
            .map(|handle| handle.join().expect("thread join"))
            .collect()
    });
    assert!(
        parallel.iter().all(|&n| n == single.matches.len()),
        "parallel pooled runs match single-thread results"
    );
}
