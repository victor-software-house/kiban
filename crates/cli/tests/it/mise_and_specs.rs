use std::fmt::Write as _;

use indoc::{formatdoc, indoc};
use rstest::rstest;

use crate::common::{Suite, check_dir_with_selectors, fixture_dir, render_diagnostics};

#[rstest]
#[case::short_script_task("mise/short-script-task")]
#[case::inline_script("mise/inline-script")]
#[case::no_and_chain("mise/no-and-chain")]
#[case::no_nested_mise("mise/no-nested-mise")]
#[case::no_flat_conf_d("mise/no-flat-conf-d")]
#[case::no_task_tools("mise/no-task-tools")]
#[case::no_wrapped_task_script("mise/no-wrapped-task-script")]
#[case::no_tera_args("mise/no-tera-args")]
#[case::no_inline_mise_env("mise/no-inline-mise-env")]
fn mise_layout_flags_each_rule(#[case] expected: &str) {
    let bad = fixture_dir("checks/mise_bad");
    let report = check_dir_with_selectors(&bad, &["mise/*"]).expect("mise check must run");
    let rendered = render_diagnostics(&report.diagnostics);
    let rules: Vec<&str> = report
        .diagnostics
        .iter()
        .map(|d| d.rule_id.as_str())
        .collect();
    assert!(
        rules.contains(&expected),
        "expected {expected} in diagnostics: {rendered}"
    );
}

#[test]
fn mise_layout_accepts_clean_layout() {
    let suite = Suite::new("mise-layout").expect("must create suite");
    let clean = suite.scenario("clean").expect("must create clean scenario");
    clean
        .file(
            "mise-tasks/check.toml",
            indoc! {r#"
                ["check:fmt"]
                run = "cargo fmt --check"

                ["check:all"]
                depends = ["check:fmt"]
            "#},
        )
        .expect("must write clean mise-tasks/check.toml");
    clean
        .file(
            "mise-tasks/check/verify.sh",
            indoc! {r#"
                #!/usr/bin/env bash
                set -euo pipefail
                line_one=1
                line_two=2
                line_three=3
                line_four=4
                line_five=5
                echo "$line_one $line_two $line_three $line_four $line_five"
            "#},
        )
        .expect("must write clean script task");

    let clean_report =
        check_dir_with_selectors(clean.path(), &["mise/*"]).expect("clean mise check must run");
    let clean_rendered = render_diagnostics(&clean_report.diagnostics);
    assert!(
        clean_report.diagnostics.is_empty(),
        "clean mise layout must have zero diagnostics: {clean_rendered}"
    );
}

#[test]
fn specs_budget_flags_over_limit_documents() {
    let suite = Suite::new("specs-budget-over").expect("must create suite");
    let over = suite.scenario("over").expect("must create scenario");
    let words = |count: usize| vec!["word"; count].join(" ");
    over.file(
        "openspec/changes/demo/proposal.md",
        formatdoc! {"
            # Proposal

            {}
        ", words(610)},
    )
    .expect("must write proposal.md");
    over.file(
        "openspec/changes/demo/design.md",
        formatdoc! {"
            # Design

            {}
        ", words(2510)},
    )
    .expect("must write design.md");
    over.file(
        "openspec/changes/demo/tasks.md",
        formatdoc! {"
            # Tasks

            - [ ] 1.1 {}

              - 2026-12-01 (run 1): {}
        ", words(1510), words(65)},
    )
    .expect("must write tasks.md");
    over.file(
        "openspec/changes/demo/specs/core/spec.md",
        formatdoc! {"
            # Spec

            {}
        ", words(1210)},
    )
    .expect("must write spec.md");
    over.file(
        "openspec/changes/demo/research.md",
        formatdoc! {"
            # Research

            {}
        ", words(2510)},
    )
    .expect("must write research note");

    let report =
        check_dir_with_selectors(over.path(), &["specs:budget"]).expect("specs:budget must run");
    let rendered = render_diagnostics(&report.diagnostics);
    assert_eq!(
        report.diagnostics.len(),
        6,
        "expected proposal + design + tasks + note + spec + research violations: {rendered}"
    );
    assert!(
        report
            .diagnostics
            .iter()
            .all(|d| d.rule_id == "specs/budget"),
        "all diagnostics must use specs/budget rule id"
    );
}

#[test]
fn specs_budget_allows_ref_links_notes_and_overrides() {
    let suite = Suite::new("specs-budget-ok").expect("must create suite");
    let words = |count: usize| vec!["word"; count].join(" ");

    let within = suite.scenario("within").expect("must create scenario");
    let mut proposal = formatdoc! {"
        # Proposal

        {}

    ", words(550)};
    for idx in 1..=25 {
        let _ = writeln!(
            proposal,
            r#"[ref-{idx}]: https://example.com/long/reference/path/{idx} "Title with many extra words here""#
        );
    }
    within
        .file("openspec/changes/ok/proposal.md", proposal)
        .expect("must write proposal with ref links");

    let mut tasks = String::from(indoc! {"
        # Tasks

        - [ ] 1.1 Keep tasks concise.
    "});
    for idx in 1..=40 {
        let _ = writeln!(tasks, "  - 2026-12-01 (run {idx}): {}", words(50));
    }
    within
        .file("openspec/changes/ok/tasks.md", tasks)
        .expect("must write tasks with 40 dated notes");

    let within_report = check_dir_with_selectors(within.path(), &["specs:budget"])
        .expect("within-budget check must run");
    let within_rendered = render_diagnostics(&within_report.diagnostics);
    assert!(
        within_report.diagnostics.is_empty(),
        "reference links and 40 under-cap notes must pass: {within_rendered}"
    );

    let configured = suite.scenario("configured").expect("must create scenario");
    configured
        .file(
            "kiban.luau",
            indoc! {r#"
                configure "specs/budget" { proposal = 10 }
            "#},
        )
        .expect("must write kiban.luau");
    configured
        .file(
            "openspec/changes/custom/proposal.md",
            formatdoc! {"
                # Proposal

                {}
            ", words(15)},
        )
        .expect("must write proposal.md");

    let configured_report = check_dir_with_selectors(configured.path(), &["specs/budget"])
        .expect("configured specs check must run");
    assert_eq!(configured_report.diagnostics.len(), 1);
    assert!(
        configured_report.diagnostics[0]
            .message
            .contains("over its budget of 10")
    );
}
