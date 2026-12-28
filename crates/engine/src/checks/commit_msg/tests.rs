use indoc::indoc;
use kiban_core::plan::Plan;
use rstest::rstest;
use serde_json::json;

use super::{
    COMMIT_MSG_RULE, CommentHandling, CommitMsgConfig, CommitStyle, RuleSwitch, SubjectCase,
    validate_commit_message, validate_commit_message_with_mode,
};

#[rstest]
#[case::empty("", "commit message must not be empty")]
#[case::only_comments(
    indoc! {"
        # git comment
        # another
    "},
    "commit message must not be empty"
)]
#[case::blank_subject(
    indoc! {"
           

        body line
    "},
    "commit subject must not be empty"
)]
#[case::fixup(
    "fixup! feat: something",
    "fixup, squash, and amend commits are not allowed"
)]
#[case::squash(
    "squash! feat: something",
    "fixup, squash, and amend commits are not allowed"
)]
#[case::amend(
    "amend! feat: something",
    "fixup, squash, and amend commits are not allowed"
)]
#[case::wip_prefix("WIP: work in progress", "WIP commits are not allowed")]
#[case::wip_bare("WIP", "WIP commits are not allowed")]
#[case::wip_bracket("[WIP] draft", "WIP commits are not allowed")]
#[case::wip_in_desc("feat: WIP draft", "WIP commits are not allowed")]
#[case::missing_colon(
    "add feature without type",
    "subject must follow Conventional Commits: <type>[(scope)]: <description>"
)]
#[case::missing_space_after_colon("feat:add feature", "subject must have a single space after ':'")]
#[case::double_space_after_colon(
    "feat:  add feature",
    "subject description must not be empty or start with extra spaces"
)]
#[case::empty_description(
    "feat: ",
    "subject description must not be empty or start with extra spaces"
)]
#[case::unclosed_scope("feat(cli: add flag", "commit scope must close with ')'")]
#[case::unknown_type("unknown: add flag", r#"commit type "unknown" is not allowed"#)]
#[case::empty_scope("feat(  ): add flag", "commit scope must not be empty")]
#[case::capitalized_desc("feat: Add flag", "subject description must not be capitalized")]
#[case::punctuated_subject("feat: add flag.", "subject must not end with punctuation")]
#[case::non_imperative("feat: added flag", r#"subject must use imperative mood, not "added""#)]
fn default_config_reports_expected_subject_errors(#[case] raw: &str, #[case] expected: &str) {
    let cfg = CommitMsgConfig::default();
    let diags = validate_commit_message("COMMIT_EDITMSG", raw, &cfg);
    assert!(
        diags
            .iter()
            .any(|d| d.rule_id == COMMIT_MSG_RULE && d.message == expected),
        "expected diagnostic {expected:?}, got {diags:?}"
    );
}

#[rstest]
#[case::conventional_valid("feat(cli)!: add new flag")]
#[case::merge_pr("Merge pull request #42 from org/branch")]
#[case::merge_branch("Merge branch 'main'")]
#[case::merge_remote("Merge remote-tracking branch 'origin/main'")]
#[case::merge_tag("Merge tag 'v1.0.0'")]
#[case::merge_commit("Merge commit 'abc1234'")]
#[case::scissors_ignored(
    indoc! {"
        feat: add check
        # ------------------------ >8 ------------------------
        this very long line after scissors is ignored completely even though it is over 72 chars
    "}
)]
fn default_config_accepts_valid_and_merge_subjects(#[case] raw: &str) {
    let cfg = CommitMsgConfig::default();
    let diags = validate_commit_message("COMMIT_EDITMSG", raw, &cfg);
    assert!(diags.is_empty(), "expected no diagnostics, got {diags:?}");
}

#[test]
fn validates_subject_length_freeform_case_and_body_rules() {
    let cfg = CommitMsgConfig {
        style: CommitStyle::Freeform,
        subject_case: SubjectCase::Capitalized,
        subject_length: 20,
        line_length: 30,
        ..CommitMsgConfig::default()
    };

    let lowercase_long = validate_commit_message("HEAD", "lowercase subject that exceeds 20", &cfg);
    assert!(
        lowercase_long
            .iter()
            .any(|d| d.message == "subject is too long: 33 exceeds the max length of 20"),
        "subject length error expected: {lowercase_long:?}"
    );
    assert!(
        lowercase_long
            .iter()
            .any(|d| d.message == "subject description must start with a capital letter"),
        "capitalized error expected: {lowercase_long:?}"
    );

    let body_msg = indoc! {"
        Add feature
        Missing blank line here
        https://example.com/a/very/long/exempt/url/path
        Co-authored-by: Some Very Long Trailer Name <dev@example.com>
        ftp://example.com/not-http-so-not-exempt-long-line
    "};
    let body_diags = validate_commit_message("HEAD", body_msg, &cfg);
    assert!(
        body_diags
            .iter()
            .any(|d| d.message == "subject and body must be separated by a blank line"),
        "blank line error expected: {body_diags:?}"
    );
    assert!(
        body_diags
            .iter()
            .any(|d| d.message == "line is too long: 50 exceeds the max length of 30"),
        "non-http long line error expected: {body_diags:?}"
    );
    assert_eq!(
        body_diags.len(),
        2,
        "exempt URL and trailer lines must not produce errors: {body_diags:?}"
    );

    let keep_comment = validate_commit_message_with_mode(
        "HEAD",
        indoc! {"
            Add feature

            # this comment is kept and exceeds thirty chars
        "},
        &cfg,
        CommentHandling::Keep,
    );
    assert_eq!(
        keep_comment.len(),
        1,
        "CommentHandling::Keep preserves # lines: {keep_comment:?}"
    );

    let unlimited_body = CommitMsgConfig {
        line_length: 0,
        ..cfg
    };
    let ok = validate_commit_message(
        "HEAD",
        indoc! {"
            Add feature

            This body line is arbitrarily long because line_length is zero.
        "},
        &unlimited_body,
    );
    assert!(
        ok.is_empty(),
        "line_length = 0 disables body length checks: {ok:?}"
    );
}

#[test]
fn config_from_plan_parses_all_overrides() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        COMMIT_MSG_RULE.to_owned(),
        json!({
            "style": "freeform",
            "subject_capitalized": true,
            "subject_length": 50,
            "subject_not_punctuated": false,
            "imperative_subject": false,
            "no_fixup": false,
            "no_wip": false,
            "line_length": 100,
            "merge_commit": false,
            "allowed_types": ["feat", "fix"]
        }),
    );
    let cfg = CommitMsgConfig::from_plan(&plan).expect("valid commit-msg plan override");
    assert_eq!(cfg.style, CommitStyle::Freeform, "style");
    assert_eq!(cfg.subject_case, SubjectCase::Capitalized, "subject_case");
    assert_eq!(cfg.subject_length, 50, "subject_length");
    assert_eq!(
        cfg.subject_not_punctuated,
        RuleSwitch::Disabled,
        "subject_not_punctuated"
    );
    assert_eq!(
        cfg.imperative_subject,
        RuleSwitch::Disabled,
        "imperative_subject"
    );
    assert_eq!(cfg.no_fixup, RuleSwitch::Disabled, "no_fixup");
    assert_eq!(cfg.no_wip, RuleSwitch::Disabled, "no_wip");
    assert_eq!(cfg.line_length, 100, "line_length");
    assert_eq!(cfg.merge_commit, RuleSwitch::Disabled, "merge_commit");
    assert_eq!(cfg.allowed_prefixes.len(), 2, "allowed_prefixes");
}
