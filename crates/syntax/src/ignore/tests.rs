use indoc::indoc;
use kiban_core::{
    diagnostic::{Diagnostic, Span},
    plan::{AuditLevel, DisableConfig, Severity},
};

use super::{
    MISSING_REASON_RULE, UNUSED_SUPPRESSION_RULE, apply_suppressions_with_config,
    collect_suppressions_with_config,
};
use crate::{Parser, lang::Language};

fn parse_rust(src: &str) -> crate::Tree {
    let mut parser = Parser::new();
    parser
        .set_language(&Language::Rust.grammar())
        .expect("rust grammar");
    parser.parse(src, None).expect("parse rust")
}

fn diag_at(rule_id: &str, line: usize) -> Diagnostic {
    Diagnostic {
        rule_id: rule_id.to_owned(),
        path: "src/lib.rs".to_owned(),
        span: Span {
            line,
            column: 1,
            end_line: line,
            end_column: 5,
            byte_start: 0,
            byte_end: 0,
        },
        severity: Severity::Error,
        message: "finding".to_owned(),
        note: None,
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    }
}

#[test]
fn block_disable_interval_tree_suppresses_only_overlapping_exact_rules() {
    let src = indoc! {"
        // kiban-disable rust/unwrap -- legacy boundary
        fn a() { let _ = 1; }
        // kiban-enable rust/unwrap
        fn b() { let _ = 2; }
    "};
    let tree = parse_rust(src);
    let cfg = DisableConfig::default();
    let sup = collect_suppressions_with_config("src/lib.rs", &tree, src.as_bytes(), &cfg);

    let out = apply_suppressions_with_config(
        "src/lib.rs",
        &sup,
        vec![
            diag_at("rust/unwrap", 2),
            diag_at("rust/other", 2),
            diag_at("rust/unwrap", 4),
        ],
        &cfg,
    );
    assert_eq!(out.len(), 2, "only rust/unwrap on line 2 should be muted");
    assert_eq!(out[0].rule_id, "rust/other");
    assert_eq!(out[1].span.line, 4);
}

#[test]
fn inline_block_comment_autofix_inserts_space_and_ignores_foreign_tags() {
    let src = "fn f() -> i32 { return/* kiban-disable-next-line rust/foo -- stale */42; /* eslint-disable-next-line */ }";
    let tree = parse_rust(src);
    let cfg = DisableConfig {
        prefix: "kiban-disable".to_owned(),
        on_unused_disable: AuditLevel::Error,
        on_missing_reason: AuditLevel::Error,
    };
    let sup = collect_suppressions_with_config("src/lib.rs", &tree, src.as_bytes(), &cfg);
    assert_eq!(sup.entries.len(), 1, "foreign eslint tag must be ignored");

    let out = apply_suppressions_with_config("src/lib.rs", &sup, Vec::new(), &cfg);
    assert_eq!(out.len(), 1, "unused native tag must report once");
    assert_eq!(out[0].rule_id, UNUSED_SUPPRESSION_RULE);
    let fix = out[0].fix.as_ref().expect("unused native tag has autofix");
    assert_eq!(
        fix.replacement, " ",
        "must insert space to avoid gluing tokens"
    );
    let fixed = format!(
        "{}{}{}",
        src.get(..fix.byte_start).unwrap_or(""),
        fix.replacement,
        src.get(fix.byte_end..).unwrap_or("")
    );
    assert_eq!(
        fixed, "fn f() -> i32 { return 42; /* eslint-disable-next-line */ }",
        "autofix must preserve token separation and leave foreign tag untouched"
    );
}

#[test]
fn partial_prefix_does_not_match_and_missing_reason_flags() {
    let src = indoc! {"
        // kiban-disable-next-line rust/un
        fn f() {}
    "};
    let tree = parse_rust(src);
    let cfg = DisableConfig {
        prefix: "kiban-disable".to_owned(),
        on_unused_disable: AuditLevel::Error,
        on_missing_reason: AuditLevel::Error,
    };
    let sup = collect_suppressions_with_config("src/lib.rs", &tree, src.as_bytes(), &cfg);
    let out =
        apply_suppressions_with_config("src/lib.rs", &sup, vec![diag_at("rust/unwrap", 2)], &cfg);
    assert!(
        out.iter().any(|d| d.rule_id == "rust/unwrap"),
        "partial rule prefix must not suppress rust/unwrap"
    );
    assert!(
        out.iter().any(|d| d.rule_id == MISSING_REASON_RULE),
        "missing reason must emit MISSING_REASON_RULE"
    );
    assert!(
        out.iter().any(|d| d.rule_id == UNUSED_SUPPRESSION_RULE),
        "non-matching prefix directive must be flagged unused"
    );
}

#[test]
fn inline_disable_parses_task_colon_and_equals_before_or_after_reason() {
    let src = indoc! {"
        // kiban-disable-next-line dup/exact -- task:T-104
        fn a() {}
        // kiban-disable-next-line arch/layers task=ENG-22 -- legacy boundary
        fn b() {}
        // kiban-disable-next-line rust/foo task:ENG-33 -- temporary
        fn c() {}
        // kiban-disable-next-line rust/bar -- waiting for refactor (task:T-404)
        fn d() {}
    "};
    let tree = parse_rust(src);
    let cfg = DisableConfig::default();
    let sup = collect_suppressions_with_config("src/lib.rs", &tree, src.as_bytes(), &cfg);
    assert_eq!(sup.errors, Vec::new(), "all directives carry reasons");
    let parsed: Vec<(Vec<&str>, Option<&str>)> = sup
        .entries
        .iter()
        .map(|entry| {
            (
                entry.rule_ids.iter().map(String::as_str).collect(),
                entry.task.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        parsed,
        vec![
            (vec!["dup/exact"], Some("T-104")),
            (vec!["arch/layers"], Some("ENG-22")),
            (vec!["rust/foo"], Some("ENG-33")),
            (vec!["rust/bar"], Some("T-404")),
        ],
        "must parse task:<ID> and task=<ID> without leaking into rule_ids"
    );
}
