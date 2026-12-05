use indoc::indoc;
use kiban::core::plan::Severity;

use crate::common::{Suite, check_dir, check_dir_with_selectors, fixture_dir, render_diagnostics};

#[test]
fn workflow_rules_cover_all_seven_policies_and_clean_workflows() {
    let bad = fixture_dir("checks/workflow_bad");
    let report = check_dir_with_selectors(&bad, &["workflow/*"]).expect("workflow check must run");
    let rendered = render_diagnostics(&report.diagnostics);
    let rules: Vec<&str> = report
        .diagnostics
        .iter()
        .map(|d| d.rule_id.as_str())
        .collect();
    for expected in [
        "workflow/concurrency",
        "workflow/drafts",
        "workflow/labels",
        "workflow/mise-env",
        "workflow/permissions",
        "workflow/pins",
        "workflow/scripts",
    ] {
        assert!(
            rules.contains(&expected),
            "expected {expected} in diagnostics: {rendered}"
        );
    }

    let pin_msgs: Vec<&str> = report
        .diagnostics
        .iter()
        .filter(|d| d.rule_id == "workflow/pins")
        .map(|d| d.message.as_str())
        .collect();
    let nested_present = pin_msgs.iter().any(|msg| msg.contains("./nested-action"));
    let local_present = pin_msgs.iter().any(|msg| msg.contains("./local-action"));
    assert_eq!(
        (nested_present, local_present),
        (true, false),
        "expected composite ./nested-action pin violation without ./local-action, got: {pin_msgs:?}"
    );

    let clean = fixture_dir("checks/workflow_clean");
    let clean_report =
        check_dir_with_selectors(&clean, &["workflow/*"]).expect("clean check must run");
    let clean_rendered = render_diagnostics(&clean_report.diagnostics);
    assert!(
        clean_report.diagnostics.is_empty(),
        "clean workflow must have zero diagnostics: {clean_rendered}"
    );
}

#[test]
fn workflow_exceptions_actionlint_labels_and_mise_env_matching() {
    let dir = fixture_dir("checks/workflow_exceptions");
    let report = check_dir_with_selectors(&dir, &["workflow/*"]).expect("workflow check must run");
    let rendered = render_diagnostics(&report.diagnostics);

    assert!(
        !report
            .diagnostics
            .iter()
            .any(|d| d.rule_id == "workflow/labels"),
        "actionlint.yaml label must be allowed: {rendered}"
    );
    assert!(
        !report
            .diagnostics
            .iter()
            .any(|d| d.rule_id == "workflow/mise-env"),
        "MISE_ENV on mise-action step must satisfy workflow/mise-env: {rendered}"
    );

    let script_diag = report
        .diagnostics
        .iter()
        .find(|d| d.rule_id == "workflow/scripts")
        .expect("excepted script violation must downgrade to warning");
    assert_eq!(script_diag.severity, Severity::Warn);
    assert!(
        script_diag.message.contains("one-off bootstrap script"),
        "warning must include exception reason: {}",
        script_diag.message
    );

    let perm_diag = report
        .diagnostics
        .iter()
        .find(|d| d.rule_id == "workflow/permissions")
        .expect("exception without reason must remain an error");
    assert_eq!(perm_diag.severity, Severity::Error);
}

#[test]
fn nested_indoc_inside_outer_macro_is_allowed_by_rust_multiline_rule() {
    let suite = Suite::new("nested-indoc").expect("must create suite");
    let repo = suite.scenario("macros").expect("must create scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
        "#},
    )
    .expect("must write kiban.luau");
    repo.file(
        "src/lib.rs",
        indoc! {r#"
            pub fn demo(actual: &str) {
                assert_eq!(actual, indoc! {"
                    alpha
                    beta
                "});
                let _ = format!("{}", formatdoc! {"
                    gamma
                    delta
                "});
                let _bare = "
                    unwrapped
                    multiline
                ";
            }
        "#},
    )
    .expect("must write src/lib.rs");

    let report = check_dir(repo.path()).expect("check must run");
    let rendered = render_diagnostics(&report.diagnostics);
    let multiline: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|d| d.rule_id == "rust/no-bare-multiline-string")
        .collect();
    assert_eq!(
        multiline.len(),
        1,
        "only the bare multiline literal must fail, not nested indoc!/formatdoc!: {rendered}"
    );
    assert!(multiline[0].span.line >= 10);
}
