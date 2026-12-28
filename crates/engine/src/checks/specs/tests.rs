use indoc::indoc;
use kiban_core::{error::KibanError, plan::Plan};
use rstest::rstest;
use serde_json::json;

use super::{SPECS_BUDGET_RULE, SpecsBudgets, check_budget_text, evaluate_specs_buffer};

#[test]
fn parse_env_spec_parses_all_six_budgets() {
    let parsed = SpecsBudgets::parse_env_spec(
        "proposal=100 design=200 tasks=300 note=40 spec=500 research=600",
    )
    .expect("valid budgets spec");
    assert_eq!(parsed.proposal, 100, "proposal");
    assert_eq!(parsed.design, 200, "design");
    assert_eq!(parsed.tasks, 300, "tasks");
    assert_eq!(parsed.note, 40, "note");
    assert_eq!(parsed.spec, 500, "spec");
    assert_eq!(parsed.research, 600, "research");
}

#[test]
fn parse_env_spec_rejects_empty_missing_unknown_duplicate_and_bad_numbers() {
    let empty = SpecsBudgets::parse_env_spec("   ").expect_err("empty env spec must fail");
    let KibanError::Plan(msg) = empty else {
        panic!("expected Plan error, got {empty:?}");
    };
    assert_eq!(
        msg, "OPENSPEC_BUDGETS is not set; set name=words pairs, such as proposal=600",
        "empty env spec message"
    );

    let missing = SpecsBudgets::parse_env_spec("proposal=100 design=200")
        .expect_err("missing required budget must fail");
    let KibanError::InvalidOption {
        section,
        key,
        reason,
    } = missing
    else {
        panic!("expected InvalidOption for missing budget, got {missing:?}");
    };
    assert_eq!(section, "OPENSPEC_BUDGETS", "missing section");
    assert_eq!(key, "tasks", "first missing required budget");
    assert_eq!(reason, "missing required budget", "missing reason");

    let unknown = SpecsBudgets::parse_env_spec("bogus=10").expect_err("unknown budget must fail");
    let KibanError::UnknownReference { category, name } = unknown else {
        panic!("expected UnknownReference, got {unknown:?}");
    };
    assert_eq!(category, "OPENSPEC_BUDGETS budget", "unknown category");
    assert_eq!(name, "bogus", "unknown name");

    let dup = SpecsBudgets::parse_env_spec("proposal=10 proposal=20")
        .expect_err("duplicate budget must fail");
    let KibanError::DuplicateId { entity, id } = dup else {
        panic!("expected DuplicateId, got {dup:?}");
    };
    assert_eq!(entity, "OPENSPEC_BUDGETS budget", "duplicate entity");
    assert_eq!(id, "proposal", "duplicate id");
}

#[rstest]
#[case::missing_equals("proposal", "proposal", "name=words pair with '=words' after the name")]
#[case::leading_zero("proposal=05", "proposal=05", "a positive whole number for words")]
#[case::zero_value("proposal=0", "proposal=0", "a positive whole number for words")]
#[case::non_digits("proposal=abc", "proposal=abc", "a positive whole number for words")]
fn parse_env_spec_rejects_malformed_pairs(
    #[case] input: &str,
    #[case] expected_given: &str,
    #[case] expected_hint: &str,
) {
    let err = SpecsBudgets::parse_env_spec(input).expect_err("malformed pair must fail");
    let KibanError::InvalidSetting {
        name,
        given,
        expected,
    } = err
    else {
        panic!("expected InvalidSetting, got {err:?}");
    };
    assert_eq!(name, "OPENSPEC_BUDGETS", "setting name");
    assert_eq!(given, expected_given, "given pair");
    assert_eq!(expected, expected_hint, "expected hint");
}

#[test]
fn parse_env_spec_rejects_usize_overflow() {
    let huge = "proposal=99999999999999999999999999999999999999";
    let err = SpecsBudgets::parse_env_spec(huge).expect_err("overflow must fail");
    let KibanError::Parse { format, detail } = err else {
        panic!("expected Parse error for overflow, got {err:?}");
    };
    assert_eq!(
        format,
        format!("OPENSPEC_BUDGETS `{huge}`"),
        "overflow format label"
    );
    assert!(!detail.is_empty(), "overflow detail non-empty");
}

#[test]
fn check_budget_text_handles_ref_links_archived_paths_and_evidence_notes() {
    let budgets = SpecsBudgets {
        proposal: 3,
        design: 3,
        tasks: 4,
        note: 3,
        spec: 3,
        research: 3,
    };

    assert!(
        check_budget_text(
            "openspec/changes/archive/old/proposal.md",
            "a b c d e",
            budgets
        )
        .expect("archive ignored")
        .is_empty(),
        "archived changes are skipped"
    );
    assert!(
        check_budget_text("openspec/changes/c1/other.md", "a b c d e", budgets)
            .expect("non-budget file ignored")
            .is_empty(),
        "unknown file tails are skipped"
    );

    let with_refs = indoc! {r#"
        one two
        [ref-a]: https://example.com "Quoted Title"
        [ref-b]: https://example.com (Paren Title)
        [ref-c]: https://example.com
    "#};
    assert!(
        check_budget_text("openspec/changes/c1/design.md", with_refs, budgets)
            .expect("ref links skipped")
            .is_empty(),
        "reference link definitions do not count toward words"
    );

    let over_research = check_budget_text(
        "openspec/changes/c1/research.md",
        "one two three four",
        budgets,
    )
    .expect("check research budget");
    assert_eq!(over_research.len(), 1, "research over budget flagged");

    let over_spec = check_budget_text(
        "openspec/changes/c1/specs/core/spec.md",
        "one two three four",
        budgets,
    )
    .expect("check spec budget");
    assert_eq!(over_spec.len(), 1, "spec over budget flagged");

    let tasks_doc = indoc! {"
        - [x] task one
          - 2026-01-01 note words exceeding cap
        - [ ] task two
          - 2026-01-02 trailing note exceeding cap
    "};
    let task_diags =
        check_budget_text("openspec/changes/c1/tasks.md", tasks_doc, budgets).expect("check tasks");
    assert_eq!(
        task_diags.len(),
        3,
        "tasks text plus both evidence notes exceed budgets: {task_diags:?}"
    );
}

#[test]
fn evaluate_specs_buffer_respects_pack_and_plan_overrides() {
    let inactive = Plan::default();
    assert!(
        evaluate_specs_buffer(&inactive, "openspec/changes/c1/proposal.md", "a b c d")
            .expect("inactive pack returns empty")
            .is_empty(),
        "inactive openspec pack skips check"
    );

    let mut active = Plan::default();
    active.packs.push("@std/openspec".to_owned());
    active.overrides.insert(
        SPECS_BUDGET_RULE.to_owned(),
        json!({
            "proposal": 2,
            "design": 2,
            "tasks": 2,
            "note": 2,
            "spec": 2,
            "research": 2
        }),
    );
    let diags = evaluate_specs_buffer(&active, "openspec/changes/c1/proposal.md", "one two three")
        .expect("active buffer check");
    assert_eq!(diags.len(), 1, "override proposal budget of 2 fires");
    assert!(
        evaluate_specs_buffer(&active, "README.md", "one two three")
            .expect("non-openspec path skipped")
            .is_empty(),
        "non-openspec path returns empty"
    );
}
