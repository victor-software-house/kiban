use kiban_core::plan::Severity;
use rstest::rstest;

use super::{evaluate_contracts, validate_policy_examples};
use crate::config::{
    ArchConfig, FanCapOverride, ForbiddenRule, IndependenceRule, LayerSpec, ProtectedRule,
    RequiredRule, RuleExamples,
};
use crate::graph::{ModuleEdge, ModuleGraph, ModuleNode, ModuleRole};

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

fn edge(from: usize, to: usize, line: usize) -> ModuleEdge {
    ModuleEdge {
        from,
        to,
        raw_specifier: "import".to_owned(),
        line,
        is_indirect: false,
        is_dev: false,
    }
}

#[test]
fn boundary_contracts_emit_expected_diagnostics_snapshot() {
    let graph = ModuleGraph::from_parts(
        vec![
            node(0, "crates/core/src/lib.rs", "core"),
            node(1, "crates/cli/src/lib.rs", "cli"),
            node(2, "src/features/billing/mod.rs", "app"),
            node(3, "src/features/auth/internal.rs", "app"),
            node(4, "src/facade/entry.rs", "app"),
        ],
        vec![edge(0, 1, 4), edge(2, 3, 7), edge(4, 0, 2), edge(4, 1, 3)],
    );

    let cfg = ArchConfig {
        layers: vec![LayerSpec {
            name: "workspace-layers".to_owned(),
            layers: vec!["crates/cli".to_owned(), "crates/core".to_owned()],
            container: None,
            ignore_imports: vec![("crates/nope/**".to_owned(), "crates/cli/**".to_owned())],
            because: Some("Core never depends on CLI.".to_owned()),
            examples: RuleExamples {
                allow: vec![(
                    "crates/cli/src/lib.rs".to_owned(),
                    "crates/core/src/lib.rs".to_owned(),
                )],
                deny: vec![(
                    "crates/core/src/lib.rs".to_owned(),
                    "crates/cli/src/lib.rs".to_owned(),
                )],
            },
            severity: Severity::Error,
        }],
        independence: vec![IndependenceRule {
            name: "feature-slices".to_owned(),
            modules: Vec::new(),
            slice_pattern: Some("src/features/([^/]+)/.*".to_owned()),
            ignore_imports: Vec::new(),
            because: Some("Feature slices stay independent.".to_owned()),
            examples: RuleExamples::default(),
            severity: Severity::Error,
        }],
        protected: vec![ProtectedRule {
            name: "auth-facade".to_owned(),
            root: "src/features/auth/**".to_owned(),
            facade: vec!["src/features/auth/mod.rs".to_owned()],
            ignore_imports: Vec::new(),
            because: Some("Import auth via mod.rs.".to_owned()),
            examples: RuleExamples::default(),
            severity: Severity::Error,
        }],
        required: vec![RequiredRule {
            name: "entry-needs-core".to_owned(),
            from: vec!["src/facade/entry.rs".to_owned()],
            must_import: vec!["crates/core/**".to_owned()],
            because: None,
            examples: RuleExamples::default(),
            severity: Severity::Error,
        }],
        max_fan_out: Some(1),
        max_fan_out_overrides: vec![FanCapOverride {
            glob: "src/facade/**".to_owned(),
            max_fan_out: 4,
        }],
        ..ArchConfig::default()
    };

    let (diags, _) = evaluate_contracts(&graph, &cfg).expect("evaluate contracts");
    insta::assert_snapshot!(
        "boundary_contracts_diagnostics",
        serde_json::to_string_pretty(&diags).expect("serialize diagnostics")
    );
}

#[rstest]
#[case::deny_example_passes(
    Vec::new(),
    vec![("src/c/x.rs", "src/b/y.rs")],
    false
)]
#[case::allow_example_rejected(
    vec![("src/a/x.rs", "src/b/y.rs")],
    Vec::new(),
    false
)]
#[case::both_examples_consistent(
    vec![("src/c/x.rs", "src/b/y.rs")],
    vec![("src/a/x.rs", "src/b/y.rs")],
    true
)]
fn policy_examples_validate_consistently(
    #[case] allow: Vec<(&str, &str)>,
    #[case] deny: Vec<(&str, &str)>,
    #[case] expected_ok: bool,
) {
    let cfg = ArchConfig {
        forbidden: vec![ForbiddenRule {
            name: "check-examples".to_owned(),
            from: vec!["src/a/**".to_owned()],
            to: vec!["src/b/**".to_owned()],
            allow_indirect_imports: false,
            ignore_imports: Vec::new(),
            because: None,
            examples: RuleExamples {
                allow: allow
                    .into_iter()
                    .map(|(a, b)| (a.to_owned(), b.to_owned()))
                    .collect(),
                deny: deny
                    .into_iter()
                    .map(|(a, b)| (a.to_owned(), b.to_owned()))
                    .collect(),
            },
            severity: Severity::Error,
        }],
        ..ArchConfig::default()
    };
    assert_eq!(
        validate_policy_examples(&cfg).is_ok(),
        expected_ok,
        "example validation matches expectation"
    );
}
