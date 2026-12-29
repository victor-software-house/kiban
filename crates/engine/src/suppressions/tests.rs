mod fixture;

use std::collections::{BTreeMap, BTreeSet};

use indoc::indoc;
use kiban_core::{
    diagnostic::{Diagnostic, Span},
    error::KibanError,
    plan::{Severity, SuppressionsConfig},
};
use rstest::rstest;

use self::fixture::TestDir;
use super::{
    RatchetMode, RatchetStrictness, STALE_SUPPRESSION_RULE, SuppressionRatchetFile,
    apply_check_ratchet, apply_count_ratchet, count_live, prune_saved_counts,
};

fn sample_diag(path: &str, rule_id: &str, line: usize) -> Diagnostic {
    Diagnostic {
        rule_id: rule_id.to_owned(),
        path: path.to_owned(),
        span: Span {
            line,
            column: 1,
            end_line: line,
            end_column: 4,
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
    }
}

#[test]
fn ratchet_suppresses_fails_on_growth_flags_stale_and_prunes() {
    let mut off_diag = sample_diag("src/a.rs", "rust/off", 9);
    off_diag.severity = Severity::Off;
    assert!(
        count_live(&[off_diag]).is_empty(),
        "Severity::Off diagnostics must not count toward live totals"
    );

    let two = vec![
        sample_diag("src/a.rs", "rust/unwrap", 1),
        sample_diag("src/a.rs", "rust/unwrap", 2),
    ];
    let saved = SuppressionRatchetFile {
        version: 1,
        counts: count_live(&two),
    };

    let at_cap = apply_check_ratchet(
        &saved,
        RatchetStrictness::Strict,
        &count_live(&two),
        two,
        None,
    );
    assert!(at_cap.is_empty(), "hits at saved cap must be suppressed");

    let three = vec![
        sample_diag("src/a.rs", "rust/unwrap", 1),
        sample_diag("src/a.rs", "rust/unwrap", 2),
        sample_diag("src/a.rs", "rust/unwrap", 3),
    ];
    let grown = apply_check_ratchet(
        &saved,
        RatchetStrictness::Strict,
        &count_live(&three),
        three,
        None,
    );
    assert_eq!(grown.len(), 1, "extra hit above cap must report");

    let one = vec![sample_diag("src/a.rs", "rust/unwrap", 1)];
    let live_one = count_live(&one);
    let stale = apply_check_ratchet(
        &saved,
        RatchetStrictness::Strict,
        &live_one,
        one.clone(),
        None,
    );
    assert_eq!(
        stale.first().map(|d| d.rule_id.as_str()),
        Some(STALE_SUPPRESSION_RULE),
        "strict mode must flag stale count"
    );

    let other_scope = BTreeSet::from(["src/other.rs".to_owned()]);
    let scoped_check = apply_check_ratchet(
        &saved,
        RatchetStrictness::Strict,
        &count_live(&[]),
        Vec::new(),
        Some(&other_scope),
    );
    assert!(
        scoped_check.is_empty(),
        "unscanned files must not trigger stale warnings"
    );
    let scoped_prune = prune_saved_counts(&saved, &count_live(&[]), Some(&other_scope));
    assert_eq!(
        scoped_prune.counts, saved.counts,
        "scoped prune must preserve unscanned entries"
    );

    let pruned_file = prune_saved_counts(&saved, &live_one, None);
    assert_eq!(
        pruned_file
            .counts
            .get("src/a.rs")
            .and_then(|m| m.get("rust/unwrap"))
            .copied(),
        Some(1),
        "saved cap must shrink to 1"
    );
    let after_prune = apply_check_ratchet(
        &pruned_file,
        RatchetStrictness::Strict,
        &live_one,
        one,
        None,
    );
    assert!(after_prune.is_empty(), "prune clears stale warning");
}

#[test]
fn scoped_suppress_all_check_and_empty_save_manage_disk_state() {
    let dir = TestDir::new();
    let cfg = SuppressionsConfig {
        path: ".kiban/suppressions.toml".to_owned(),
        strict: true,
    };

    let initial = vec![
        sample_diag("src/other.rs", "rule/alpha", 1),
        sample_diag("src/other.rs", "rule/beta", 2),
        sample_diag("src/scoped.rs", "rule/alpha", 1),
    ];
    let _ = apply_count_ratchet(dir.path(), &cfg, RatchetMode::SuppressAll, initial, None)
        .expect("initial suppress-all");

    let scope = BTreeSet::from(["src/scoped.rs".to_owned()]);
    let partial = vec![
        sample_diag("src/scoped.rs", "rule/alpha", 1),
        sample_diag("src/other.rs", "rule/gamma", 1),
    ];
    let _ = apply_count_ratchet(
        dir.path(),
        &cfg,
        RatchetMode::SuppressAll,
        partial,
        Some(&scope),
    )
    .expect("scoped suppress-all");

    let saved = SuppressionRatchetFile::load(&dir.path().join(&cfg.path)).expect("reload ratchet");
    let other_rules = saved.counts.get("src/other.rs").expect("other entry");
    assert_eq!(other_rules.get("rule/alpha"), Some(&1), "alpha preserved");
    assert_eq!(other_rules.get("rule/beta"), Some(&1), "beta preserved");
    assert_eq!(other_rules.get("rule/gamma"), Some(&1), "gamma merged");

    let check_out = apply_count_ratchet(
        dir.path(),
        &cfg,
        RatchetMode::Check,
        vec![sample_diag("src/scoped.rs", "rule/alpha", 1)],
        Some(&scope),
    )
    .expect("check against saved ratchet");
    assert!(check_out.is_empty(), "scoped check suppresses saved hit");

    let after_prune = apply_count_ratchet(dir.path(), &cfg, RatchetMode::Prune, Vec::new(), None)
        .expect("full prune");
    assert!(after_prune.is_empty(), "full prune emits no errors");
    assert!(
        !dir.path().join(&cfg.path).is_file(),
        "empty ratchet save must remove the file"
    );

    let missing = SuppressionRatchetFile::load(&dir.path().join(&cfg.path))
        .expect("missing ratchet file loads as default");
    assert_eq!(missing.version, 1, "default version");
    assert!(missing.counts.is_empty(), "default counts empty");

    let mut weird = SuppressionRatchetFile {
        version: 1,
        counts: BTreeMap::new(),
    };
    let mut weird_key = String::from("src/a\"b\\c\u{08}\t");
    weird_key.push('\n');
    weird_key.push_str("\u{0C}\r\x07.rs");
    weird
        .counts
        .entry(weird_key)
        .or_default()
        .insert("rule/x".to_owned(), 1);
    let weird_path = dir.path().join(".kiban/weird.toml");
    weird.save(&weird_path).expect("save escaped toml");
    let loaded_weird = SuppressionRatchetFile::load(&weird_path).expect("parse escaped toml");
    assert_eq!(loaded_weird.counts, weird.counts, "escaped keys round-trip");
}

#[test]
fn load_reports_io_parse_and_unknown_option_errors() {
    let dir = TestDir::new();

    let bad_utf8 = dir.write_bytes("bad-utf8.toml", &[0xff, 0xfe]);
    let io_err = SuppressionRatchetFile::load(&bad_utf8).expect_err("invalid utf8 must fail");
    let KibanError::Io { path, source: _ } = io_err else {
        panic!("expected Io error, got {io_err:?}");
    };
    assert_eq!(path, bad_utf8, "io error path");

    let malformed = dir.write_bytes(
        "malformed.toml",
        indoc! {b"
            [counts
            not valid =
        "},
    );
    let parse_err = SuppressionRatchetFile::load(&malformed).expect_err("malformed toml must fail");
    let KibanError::Parse { format, detail } = parse_err else {
        panic!("expected Parse error, got {parse_err:?}");
    };
    assert_eq!(
        format,
        format!("suppressions file {}", malformed.display()),
        "parse format label"
    );
    assert!(!detail.is_empty(), "parse detail non-empty");

    let unknown = dir.write_bytes(
        "unknown.toml",
        indoc! {b"
            version = 1
            extra = true
        "},
    );
    let unk_err = SuppressionRatchetFile::load(&unknown).expect_err("unknown key must fail");
    let KibanError::UnknownOption { section, key } = unk_err else {
        panic!("expected UnknownOption, got {unk_err:?}");
    };
    assert_eq!(
        section,
        format!("suppressions file {}", unknown.display()),
        "unknown option section"
    );
    assert_eq!(key, "extra", "unknown option key");
}

#[rstest]
#[case::version_string(r#"version = "1""#, "version", "expected non-negative u32 integer")]
#[case::version_negative("version = -1", "version", "expected non-negative u32 integer")]
#[case::version_overflow("version = 5000000000", "version", "expected non-negative u32 integer")]
#[case::counts_not_table(r#"counts = "nope""#, "counts", "expected TOML table")]
#[case::counts_file_not_table(
    indoc! {r#"
        [counts]
        "src/a.rs" = 3
    "#},
    "counts.src/a.rs",
    "expected TOML table"
)]
#[case::counts_rule_negative(
    indoc! {r#"
        [counts."src/a.rs"]
        "rust/unwrap" = -2
    "#},
    "counts.src/a.rs.rust/unwrap",
    "expected non-negative integer"
)]
#[case::counts_rule_string(
    indoc! {r#"
        [counts."src/a.rs"]
        "rust/unwrap" = "two"
    "#},
    "counts.src/a.rs.rust/unwrap",
    "expected non-negative integer"
)]
fn load_rejects_invalid_schema_fields(
    #[case] body: &str,
    #[case] expected_key: &str,
    #[case] expected_reason: &str,
) {
    let dir = TestDir::new();
    let path = dir.write_bytes("suppressions.toml", body.as_bytes());
    let err = SuppressionRatchetFile::load(&path).expect_err("invalid schema must fail");
    let KibanError::InvalidOption {
        section,
        key,
        reason,
    } = err
    else {
        panic!("expected InvalidOption, got {err:?}");
    };
    assert_eq!(section, path.display().to_string(), "error section path");
    assert_eq!(key, expected_key, "error key");
    assert_eq!(reason, expected_reason, "error reason");
}
