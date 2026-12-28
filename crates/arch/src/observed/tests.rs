use indoc::indoc;
use rstest::rstest;

use super::{diff_observed_boundaries, scan_unified_diff_regressions};
use crate::{
    config::{DiffGuardConfig, ObservedConfig},
    graph::{ModuleEdge, ModuleGraph, ModuleNode, ModuleRole},
};

fn node(id: usize, path: &str, owner: &str) -> ModuleNode {
    ModuleNode {
        id,
        path: path.to_owned(),
        module_key: path.to_owned(),
        owner: owner.to_owned(),
        role: ModuleRole::Public,
        parse_healthy: true,
        stub_hash: [0; 32],
    }
}

#[test]
fn flags_first_ever_directory_crossing_against_baseline() {
    let nodes = vec![
        node(0, "src/api/handler.rs", "app"),
        node(1, "src/db/conn.rs", "app"),
    ];
    let baseline = ModuleGraph::from_parts(nodes.clone(), Vec::new());
    let current = ModuleGraph::from_parts(
        nodes,
        vec![ModuleEdge {
            from: 0,
            to: 1,
            raw_specifier: "crate::db::conn".to_owned(),
            line: 3,
            is_indirect: false,
            is_dev: false,
        }],
    );

    let crossings = diff_observed_boundaries(&baseline, &current, &ObservedConfig::default());
    insta::assert_snapshot!(
        "observed_boundary_crossing",
        serde_json::to_string_pretty(&crossings).expect("json")
    );
}

#[rstest]
#[case::inline_disable(
    indoc! {r"
        +++ b/src/api/handler.rs
        @@ -1,2 +1,3 @@
         fn run() {}
        +#[allow(clippy::unwrap_used)]
    "},
    "arch/diff-disable"
)]
#[case::skipped_test(
    indoc! {r"
        +++ b/src/api/tests.rs
        @@ -1,2 +1,3 @@
         #[test]
        +#[ignore]
    "},
    "arch/diff-skipped-test"
)]
#[case::config_weakened(
    indoc! {r#"
        +++ b/.kiban/init.luau
        @@ -5,1 +5,2 @@
        +severity = "off"
    "#},
    "arch/diff-config-weakened"
)]
fn diff_guard_flags_each_regression_category(#[case] diff: &str, #[case] expected_rule: &str) {
    let regressions = scan_unified_diff_regressions(diff, &DiffGuardConfig::default());
    let rule_ids: Vec<&str> = regressions.iter().map(|d| d.rule_id.as_str()).collect();
    assert_eq!(
        rule_ids,
        vec![expected_rule],
        "diff guard emits expected rule id"
    );
}

#[test]
fn observed_boundaries_flag_cross_owner_edges_and_diff_handles_plus_plus_lines() {
    let nodes = vec![
        node(0, "crates/api/src/lib.rs", "api"),
        node(1, "crates/db/src/lib.rs", "db"),
    ];
    let baseline = ModuleGraph::from_parts(nodes.clone(), Vec::new());
    let current = ModuleGraph::from_parts(
        nodes,
        vec![ModuleEdge {
            from: 0,
            to: 1,
            raw_specifier: "db::conn".to_owned(),
            line: 2,
            is_indirect: false,
            is_dev: false,
        }],
    );
    let diags = diff_observed_boundaries(&baseline, &current, &ObservedConfig::default());
    assert!(
        diags
            .iter()
            .any(|d| d.message.contains("crate/package crossing")),
        "owner crossing emitted"
    );

    let diff = indoc! {r"
        --- a/src/a.rs
        +++ b/src/a.rs
        @@ -1,2 +1,4 @@
        -old
         ctx
        +++ b/fake.rs
        +#[allow(dead_code)]
        \ No newline at end of file
    "};
    let regs = scan_unified_diff_regressions(diff, &DiffGuardConfig::default());
    assert_eq!(regs.len(), 1, "one disable found inside hunk");
    assert_eq!(
        regs.first().map(|d| (d.path.as_str(), d.span.line)),
        Some(("src/a.rs", 3)),
        "++ line inside hunk must not hijack current_file or line numbers"
    );
}
