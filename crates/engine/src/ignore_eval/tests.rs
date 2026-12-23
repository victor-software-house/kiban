use kiban_core::plan::{AuditLevel, IgnoreConfig, IgnoreEntry, Severity};

use super::{MISSING_IGNORE_REASON_RULE, UNUSED_IGNORE_RULE, filter_ignored_paths};

#[test]
fn ordered_negation_and_per_entry_unused_override_work() {
    let paths = vec![
        "generated/other.rs".to_owned(),
        "generated/keep.rs".to_owned(),
        "src/lib.rs".to_owned(),
    ];
    let cfg = IgnoreConfig {
        entries: vec![
            IgnoreEntry {
                paths: vec!["generated/**".to_owned(), "!generated/keep.rs".to_owned()],
                reason: Some("generated parser output".to_owned()),
                task: None,
                on_unused: None,
            },
            IgnoreEntry {
                paths: vec!["shared-template-absent/**".to_owned()],
                reason: Some("shared template glob".to_owned()),
                task: None,
                on_unused: Some(AuditLevel::Ignore),
            },
            IgnoreEntry {
                paths: vec!["dead-local/**".to_owned()],
                reason: None,
                task: None,
                on_unused: None,
            },
        ],
        on_unused_ignore: AuditLevel::Error,
        on_missing_reason: AuditLevel::Warn,
    };

    let (ignored, diags) = filter_ignored_paths(&paths, &cfg).expect("filter");
    assert_eq!(
        ignored,
        vec![true, false, false],
        "negation must re-include generated/keep.rs"
    );
    let summary: Vec<(&str, Severity, &str)> = diags
        .iter()
        .map(|d| (d.rule_id.as_str(), d.severity, d.message.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            (
                UNUSED_IGNORE_RULE,
                Severity::Error,
                r#"unused ignore entry ["dead-local/**"]"#,
            ),
            (
                MISSING_IGNORE_REASON_RULE,
                Severity::Warn,
                r#"ignore entry ["dead-local/**"] is missing `reason`"#,
            ),
        ],
        "only dead-local triggers unused + missing-reason while shared template glob stays silent"
    );
}
