mod fixture;

use indoc::indoc;
use kiban_core::{
    diagnostic::Span,
    plan::{AuditLevel, ResolvedTaskRow, Severity, TaskQueueConfig, TaskQueueSchema},
};
use rstest::rstest;

use self::fixture::QueueDir;
use super::{
    CLOSED_TASK_RULE, INVALID_TASK_MANIFEST_RULE, MISSING_REMOVAL_CRITERIA_RULE,
    MISSING_TASK_LINK_RULE, MISSING_TASK_SOURCE_RULE, ResolverTrustMode, SuppressionOrigin,
    SuppressionSite, TaskManifestCache, TaskState, UNKNOWN_TASK_RULE, audit_suppression_sites,
};

fn span_line(line: usize) -> Span {
    Span {
        line,
        column: 1,
        end_line: line,
        end_column: 20,
        byte_start: 0,
        byte_end: 0,
    }
}

#[test]
fn task_manifest_cache_parses_yaml_json_nested_paths_and_caches_by_hash() {
    let dir = QueueDir::new("cache-hash");
    dir.write(
        "tasks.yaml",
        indoc! {"
            tasks:
              - id: T-101
                status: open
                acceptance_criteria:
                  - Remove skip for dup/exact
              - id: T-104
                status: done
        "},
    );

    let mut config = TaskQueueConfig {
        enabled: Some(true),
        ..TaskQueueConfig::default()
    };
    let mut cache = TaskManifestCache::new();

    let first = cache.load_index(dir.path(), &config, &[]);
    assert_eq!(first.diagnostics, Vec::new(), "valid YAML manifest");
    assert_eq!(cache.rebuilds(), 1, "first load parses once");
    assert_eq!(
        first.index.get("T-101").map(|r| r.state),
        Some(TaskState::Open)
    );
    assert_eq!(
        first.index.get("T-104").map(|r| r.state),
        Some(TaskState::Closed)
    );
    assert_eq!(first.index.get("T-104").and_then(|r| r.row.line), Some(6));

    let second = cache.load_index(dir.path(), &config, &[]);
    assert_eq!(second.diagnostics, Vec::new());
    assert_eq!(cache.rebuilds(), 1, "unchanged content hits BLAKE3 cache");

    dir.write(
        "tasks.yaml",
        indoc! {"
            tasks:
              - id: T-101
                status: done
        "},
    );
    let third = cache.load_index(dir.path(), &config, &[]);
    assert_eq!(cache.rebuilds(), 2, "edited file invalidates and rebuilds");
    assert_eq!(
        third.index.get("T-101").map(|r| r.state),
        Some(TaskState::Closed)
    );

    dir.write(
        "queue.json",
        r#"{"sprint":{"items":[{"key":"ENG-9","state":"active","notes":"drop rust/foo"}]}}"#,
    );
    config.sources = Some(vec!["queue.json".to_owned()]);
    config.schema = TaskQueueSchema {
        items_path: Some("sprint.items".to_owned()),
        id_field: "key".to_owned(),
        status_field: "state".to_owned(),
        criteria_field: "notes".to_owned(),
        open_statuses: vec!["active".to_owned()],
        closed_statuses: vec!["shipped".to_owned()],
    };
    let custom = cache.load_index(dir.path(), &config, &[]);
    assert_eq!(custom.diagnostics, Vec::new(), "custom JSON schema works");
    let rec = custom.index.get("ENG-9").expect("ENG-9 indexed");
    assert_eq!(rec.state, TaskState::Open);
    assert_eq!(rec.row.criteria_text, "drop rust/foo");
}

#[test]
fn task_manifest_supports_root_list_and_reports_missing_or_malformed_files() {
    let dir = QueueDir::new("root-list");
    dir.write(
        "list.yaml",
        indoc! {"
            - id: R-1
              status: queued
        "},
    );

    let mut cache = TaskManifestCache::new();
    let cfg = TaskQueueConfig {
        sources: Some(vec!["list.yaml".to_owned()]),
        ..TaskQueueConfig::default()
    };
    let loaded = cache.load_index(dir.path(), &cfg, &[]);
    assert_eq!(loaded.diagnostics, Vec::new());
    assert_eq!(
        loaded.index.get("R-1").map(|r| r.state),
        Some(TaskState::Open)
    );

    let missing_cfg = TaskQueueConfig {
        sources: Some(vec!["absent.yaml".to_owned()]),
        on_missing_source: AuditLevel::Warn,
        ..TaskQueueConfig::default()
    };
    let missing = cache.load_index(dir.path(), &missing_cfg, &[]);
    assert_eq!(missing.diagnostics.len(), 1);
    assert_eq!(missing.diagnostics[0].rule_id, MISSING_TASK_SOURCE_RULE);
    assert_eq!(missing.diagnostics[0].severity, Severity::Warn);

    dir.write("bad.json", "{ not valid json");
    let bad_cfg = TaskQueueConfig {
        sources: Some(vec!["bad.json".to_owned()]),
        ..TaskQueueConfig::default()
    };
    let bad = cache.load_index(dir.path(), &bad_cfg, &[]);
    assert_eq!(bad.diagnostics.len(), 1);
    assert_eq!(bad.diagnostics[0].rule_id, INVALID_TASK_MANIFEST_RULE);
    assert_eq!(bad.diagnostics[0].severity, Severity::Error);
}

#[rstest]
#[case::closed_error(AuditLevel::Error, Some(Severity::Error))]
#[case::closed_warn(AuditLevel::Warn, Some(Severity::Warn))]
#[case::closed_ignore(AuditLevel::Ignore, None)]
fn audit_suppression_sites_checks_all_modes_and_exact_spans(
    #[case] on_closed: AuditLevel,
    #[case] expected_closed_severity: Option<Severity>,
) {
    let dir = QueueDir::new("audit-sites");
    let rows = vec![
        ResolvedTaskRow {
            id: "T-104".to_owned(),
            status: "done".to_owned(),
            criteria_text: String::new(),
            source_path: "tasks.yaml".to_owned(),
            line: Some(4),
        },
        ResolvedTaskRow {
            id: "T-202".to_owned(),
            status: "open".to_owned(),
            criteria_text: "refactor parser module".to_owned(),
            source_path: "tasks.yaml".to_owned(),
            line: Some(8),
        },
        ResolvedTaskRow {
            id: "T-303".to_owned(),
            status: "open".to_owned(),
            criteria_text: "remove dup/exact skip after rewrite".to_owned(),
            source_path: "tasks.yaml".to_owned(),
            line: Some(12),
        },
    ];
    let config = TaskQueueConfig {
        enabled: Some(true),
        sources: Some(Vec::new()),
        on_unknown_task: AuditLevel::Error,
        on_closed_task: on_closed,
        on_missing_removal_criteria: AuditLevel::Warn,
        require_task_for_rules: vec!["arch/*".to_owned()],
        require_task_on_ignore: true,
        ..TaskQueueConfig::default()
    };
    let mut cache = TaskManifestCache::new();
    let loaded = cache.load_index(dir.path(), &config, &rows);
    assert_eq!(loaded.diagnostics, Vec::new());

    let sites = vec![
        SuppressionSite {
            origin: SuppressionOrigin::InlineDisable,
            path: "src/parser.rs".to_owned(),
            span: span_line(10),
            targets: vec!["dup/exact".to_owned()],
            task: Some("T-104".to_owned()),
        },
        SuppressionSite {
            origin: SuppressionOrigin::RootIgnore,
            path: ".kiban/init.luau".to_owned(),
            span: span_line(1),
            targets: vec!["legacy/**".to_owned()],
            task: Some("T-999".to_owned()),
        },
        SuppressionSite {
            origin: SuppressionOrigin::InlineDisable,
            path: "src/engine.rs".to_owned(),
            span: span_line(22),
            targets: vec!["dup/exact".to_owned()],
            task: Some("T-202".to_owned()),
        },
        SuppressionSite {
            origin: SuppressionOrigin::InlineDisable,
            path: "src/ok.rs".to_owned(),
            span: span_line(5),
            targets: vec!["dup/exact".to_owned()],
            task: Some("T-303".to_owned()),
        },
        SuppressionSite {
            origin: SuppressionOrigin::InlineDisable,
            path: "src/layers.rs".to_owned(),
            span: span_line(14),
            targets: vec!["arch/layers".to_owned()],
            task: None,
        },
        SuppressionSite {
            origin: SuppressionOrigin::InlineDisable,
            path: "src/style.rs".to_owned(),
            span: span_line(3),
            targets: vec!["style/line-limit".to_owned()],
            task: None,
        },
        SuppressionSite {
            origin: SuppressionOrigin::NestedIgnore,
            path: "pkg/.kibanignore".to_owned(),
            span: span_line(2),
            targets: vec!["gen/**".to_owned()],
            task: None,
        },
    ];

    let diags =
        audit_suppression_sites(&config, &loaded.index, &sites, ResolverTrustMode::Complete)
            .expect("audit succeeds");

    let closed = diags.iter().find(|d| d.rule_id == CLOSED_TASK_RULE);
    assert_eq!(closed.map(|d| d.severity), expected_closed_severity);
    if let Some(diag) = closed {
        assert_eq!(diag.path, "src/parser.rs");
        assert_eq!(diag.span.line, 10);
    }

    let unknown = diags
        .iter()
        .find(|d| d.rule_id == UNKNOWN_TASK_RULE)
        .expect("T-999 unknown");
    assert_eq!(unknown.path, ".kiban/init.luau");
    assert_eq!(unknown.severity, Severity::Error);

    let criteria = diags
        .iter()
        .find(|d| d.rule_id == MISSING_REMOVAL_CRITERIA_RULE)
        .expect("T-202 missing criteria");
    assert_eq!(criteria.path, "src/engine.rs");
    assert_eq!(criteria.span.line, 22);
    assert_eq!(criteria.severity, Severity::Warn);

    let missing_links: Vec<(&str, usize)> = diags
        .iter()
        .filter(|d| d.rule_id == MISSING_TASK_LINK_RULE)
        .map(|d| (d.path.as_str(), d.span.line))
        .collect();
    assert_eq!(
        missing_links,
        vec![("pkg/.kibanignore", 2), ("src/layers.rs", 14)],
        "protected inline rule and nested ignore must require task links while unprotected style rule passes"
    );
}
