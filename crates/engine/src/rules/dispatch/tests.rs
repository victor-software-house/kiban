use kiban_core::{
    diagnostic::{Diagnostic, Span},
    plan::{SanityConfig, Severity},
};
use kiban_syntax::{Parser, lang::Language};

use super::{
    DeclarativeRulePayload, DiagnosticTemplate, DirOverrideCache, DirOverrideRule, RuleEnum,
    SANITY_BREAKER_RULE, apply_sanity_breakers, collect_tree_node_ids, evaluate_rules_bucketed,
};
use crate::files::compile_glob_set;

#[test]
fn bucketed_dispatch_and_dir_cache_match_oracle() {
    let src = r#"fn main() { let _ = "a"; let _ = "b"; }"#;
    let mut parser = Parser::new();
    let grammar = Language::Rust.try_grammar().expect("rust grammar");
    parser.set_language(&grammar).expect("rust grammar");
    let tree = parser.parse(src, None).expect("parse rust");
    let file_node_ids = collect_tree_node_ids(&tree);
    let kind_id = grammar.id_for_node_kind("string_literal", true);

    let rules = vec![RuleEnum::from_payload(DeclarativeRulePayload {
        diagnostic: DiagnosticTemplate::new(
            "custom/str".to_owned(),
            Severity::Error,
            "string found".to_owned(),
        ),
        files: None,
        selector: "string_literal".to_owned(),
        selector_kind_id: (kind_id != 0).then_some(kind_id),
        pattern: None,
        allow: vec!["b".to_owned()],
    })];

    let (diags, timings) = evaluate_rules_bucketed::<true>(
        &rules,
        "src/main.rs",
        &tree,
        src.as_bytes(),
        &file_node_ids,
    );
    assert_eq!(diags.len(), 1, r#"allow list must skip "b" and report "a""#);
    assert!(
        timings.contains_key("custom/str"),
        "TIMINGS=true records rule time"
    );

    let mut cache = DirOverrideCache::new(vec![DirOverrideRule {
        config_id: 7,
        files: compile_glob_set(&["crates/foo/**".to_owned()]).expect("glob"),
        exclude_files: Some(compile_glob_set(&["crates/foo/gen/**".to_owned()]).expect("glob")),
    }]);
    assert_eq!(cache.resolve("crates/foo/a.rs"), 7);
    assert_eq!(cache.resolve("crates/foo/b.rs"), 7);
    assert_eq!(cache.resolve("crates/foo/gen/x.rs"), 0);
}

#[test]
fn sanity_breaker_halts_runaway_hits_on_syntax_error_file() {
    let broken = "fn broken( { let x = ;;;";
    let mut parser = Parser::new();
    let grammar = Language::Rust.try_grammar().expect("rust grammar");
    parser.set_language(&grammar).expect("rust grammar");
    let tree = parser.parse(broken, None).expect("parse broken");
    assert!(
        tree.root_node().has_error(),
        "fixture must have syntax error"
    );

    let fake: Vec<Diagnostic> = (0..10)
        .map(|i| Diagnostic {
            rule_id: "rust/demo".to_owned(),
            path: "src/broken.rs".to_owned(),
            span: Span {
                line: i + 1,
                column: 1,
                end_line: i + 1,
                end_column: 2,
                byte_start: 0,
                byte_end: 0,
            },
            severity: Severity::Error,
            message: "hit".to_owned(),
            note: None,
            fix: None,
            related: Vec::new(),
            rich_message: None,
            rich_note: None,
        })
        .collect();

    let cfg = SanityConfig {
        max_per_rule_per_file: 3,
        max_total_per_file: 10,
    };
    let out = apply_sanity_breakers("src/broken.rs", &tree, cfg, fake);
    assert_eq!(out.len(), 4, "3 kept hits plus 1 circuit breaker notice");
    assert_eq!(
        out.last().map(|d| d.rule_id.as_str()),
        Some(SANITY_BREAKER_RULE),
        "last entry must be sanity breaker notice"
    );
}
