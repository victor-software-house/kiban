use indoc::indoc;
use kiban::core::plan::Severity;
use rstest::rstest;

use crate::common::{Suite, check_dir, check_dir_with_selectors, fixture_dir, render_diagnostics};

#[rstest]
#[case::concurrency("workflow/concurrency")]
#[case::drafts("workflow/drafts")]
#[case::labels("workflow/labels")]
#[case::mise_env("workflow/mise-env")]
#[case::permissions("workflow/permissions")]
#[case::pins("workflow/pins")]
#[case::scripts("workflow/scripts")]
fn workflow_rules_flag_each_policy(#[case] expected: &str) {
    let bad = fixture_dir("checks/workflow_bad");
    let report = check_dir_with_selectors(&bad, &["workflow/*"]).expect("workflow check must run");
    let rendered = render_diagnostics(&report.diagnostics);
    assert!(
        report.diagnostics.iter().any(|d| d.rule_id == expected),
        "expected {expected} in diagnostics: {rendered}"
    );
}

#[test]
fn workflow_rules_flag_nested_pins_and_accept_clean_workflows() {
    let bad = fixture_dir("checks/workflow_bad");
    let report = check_dir_with_selectors(&bad, &["workflow/*"]).expect("workflow check must run");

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

#[test]
fn bare_multiline_allows_ctl_core_auto_dedent_code_block_only() {
    let suite = Suite::new("ctl-code-block").expect("must create suite");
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
        indoc! {r##"
            pub fn demo() {
                let _a = doc! { code_block("yaml") { "
                    key: value
                " } code_block { "
                    plain: block
                " } };
                let _b = vec![topic! { code_block("sh") { r#"
                    echo ok
                "# } }];
                let _bad_verbatim = doc! { code_block(verbatim "yaml") { "
                    not_dedented: true
                " } };
                let _bad_p = doc! { p { "
                    bare paragraph
                " } };
            }
        "##},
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
        2,
        "only verbatim code_block and p bare multiline literals must fail: {rendered}"
    );
    assert!(multiline[0].span.line >= 10);
    assert!(multiline[1].span.line >= 13);
}
