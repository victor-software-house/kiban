use std::collections::BTreeSet;

use rstest::rstest;

use super::{evaluate_contracts, validate_policy_examples};
use crate::{
    config::{
        ArchConfig, FanCapOverride, ForbiddenRule, IndependenceRule, LayerSpec, ProtectedRule,
        RequiredRule, RuleExamples, RuleMeta,
    },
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
            meta: RuleMeta::builder()
                .name("workspace-layers")
                .because("Core never depends on CLI.")
                .build(),
            layers: vec!["crates/cli".to_owned(), "crates/core".to_owned()],
            container: None,
            ignore_imports: vec![("crates/nope/**".to_owned(), "crates/cli/**".to_owned())],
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
        }],
        independence: vec![IndependenceRule {
            meta: RuleMeta::builder()
                .name("feature-slices")
                .because("Feature slices stay independent.")
                .build(),
            modules: Vec::new(),
            slice_pattern: Some("src/features/([^/]+)/.*".to_owned()),
            ignore_imports: Vec::new(),
            examples: RuleExamples::default(),
        }],
        protected: vec![ProtectedRule {
            meta: RuleMeta::builder()
                .name("auth-facade")
                .because("Import auth via mod.rs.")
                .build(),
            root: "src/features/auth/**".to_owned(),
            facade: vec!["src/features/auth/mod.rs".to_owned()],
            ignore_imports: Vec::new(),
            examples: RuleExamples::default(),
        }],
        required: vec![RequiredRule {
            meta: RuleMeta::builder().name("entry-needs-core").build(),
            from: vec!["src/facade/entry.rs".to_owned()],
            must_import: vec!["crates/core/**".to_owned()],
            examples: RuleExamples::default(),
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
            meta: RuleMeta::builder().name("check-examples").build(),
            from: vec!["src/a/**".to_owned()],
            to: vec!["src/b/**".to_owned()],
            allow_indirect_imports: false,
            ignore_imports: Vec::new(),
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
        }],
        ..ArchConfig::default()
    };
    assert_eq!(
        validate_policy_examples(&cfg).is_ok(),
        expected_ok,
        "example validation matches expectation"
    );
}

#[test]
fn evaluates_forbidden_transitive_dev_filtering_fan_in_sdp_disjoint_and_required() {
    let mut dev_edge = edge(1, 3, 5);
    dev_edge.is_dev = true;
    let graph = ModuleGraph::from_parts(
        vec![
            node(0, "src/ui/view.rs", "ui"),
            node(1, "src/svc/bridge.rs", "svc"),
            node(2, "src/db/store.rs", "db"),
            node(3, "src/secret/keys.rs", "secret"),
            node(4, "src/isolated/a.rs", "splitpkg"),
            node(5, "src/isolated/b.rs", "splitpkg"),
            node(6, "src/features/authz/pub.rs", "app"),
        ],
        vec![
            edge(0, 1, 2),
            edge(1, 2, 3),
            dev_edge,
            edge(2, 0, 9),
            edge(0, 6, 11),
        ],
    );

    let cfg = ArchConfig {
        forbidden: vec![
            ForbiddenRule {
                meta: RuleMeta::builder()
                    .name("no-ui-db")
                    .because("UI must not reach DB transitively.")
                    .build(),
                from: vec!["src/ui/**".to_owned()],
                to: vec!["src/db/**".to_owned()],
                allow_indirect_imports: false,
                ignore_imports: vec![("src/ui/none.rs".to_owned(), "src/db/none.rs".to_owned())],
                examples: RuleExamples::default(),
            },
            ForbiddenRule {
                meta: RuleMeta::builder().name("no-ui-secret").build(),
                from: vec!["src/ui/**".to_owned()],
                to: vec!["src/secret/**".to_owned()],
                allow_indirect_imports: false,
                ignore_imports: Vec::new(),
                examples: RuleExamples::default(),
            },
        ],
        protected: vec![ProtectedRule {
            meta: RuleMeta::builder().name("auth-boundary").build(),
            root: "src/features/auth".to_owned(),
            facade: vec!["src/features/auth/mod.rs".to_owned()],
            ignore_imports: Vec::new(),
            examples: RuleExamples::default(),
        }],
        required: vec![RequiredRule {
            meta: RuleMeta::builder()
                .name("svc-audit")
                .because("Services import audit.")
                .build(),
            from: vec!["src/svc/**".to_owned()],
            must_import: vec!["src/audit/**".to_owned()],
            examples: RuleExamples::default(),
        }],
        max_fan_in: Some(0),
        enforce_sdp: true,
        flag_disjoint_packages: true,
        ..ArchConfig::default()
    };

    let (diags, _) = evaluate_contracts(&graph, &cfg).expect("evaluate contracts");
    let rules: BTreeSet<&str> = diags.iter().map(|d| d.rule_id.as_str()).collect();
    assert_eq!(
        rules,
        BTreeSet::from([
            "arch/disjoint-package",
            "arch/fan-in",
            "arch/forbidden",
            "arch/required",
            "arch/sdp",
            "arch/stale-waiver",
        ]),
        "emitted contract rules match transitive, fan-in, required, disjoint, and stale-waiver checks"
    );
    assert!(
        !diags.iter().any(|d| d.message.contains("no-ui-secret")),
        "dev edge svc->secret must not leak into transitive prod reachability"
    );
}

#[rstest]
#[case::layer_allow_rejected(ArchConfig {
    layers: vec![LayerSpec {
        meta: RuleMeta::builder().name("l").build(),
        layers: vec!["top".to_owned(), "bot".to_owned()],
        container: Some("src".to_owned()),
        ignore_imports: Vec::new(),
        examples: RuleExamples {
            allow: vec![("src/bot/a.rs".to_owned(), "src/top/b.rs".to_owned())],
            deny: Vec::new(),
        },
    }],
    ..ArchConfig::default()
})]
#[case::layer_deny_passed(ArchConfig {
    layers: vec![LayerSpec {
        meta: RuleMeta::builder().name("l").build(),
        layers: vec!["top".to_owned(), "bot".to_owned()],
        container: None,
        ignore_imports: Vec::new(),
        examples: RuleExamples {
            allow: Vec::new(),
            deny: vec![("top/a.rs".to_owned(), "bot/b.rs".to_owned())],
        },
    }],
    ..ArchConfig::default()
})]
#[case::independence_allow_rejected(ArchConfig {
    independence: vec![IndependenceRule {
        meta: RuleMeta::builder().name("ind").build(),
        modules: vec!["src/a/**".to_owned(), "src/b/**".to_owned()],
        slice_pattern: None,
        ignore_imports: Vec::new(),
        examples: RuleExamples {
            allow: vec![("src/a/x.rs".to_owned(), "src/b/y.rs".to_owned())],
            deny: Vec::new(),
        },
    }],
    ..ArchConfig::default()
})]
#[case::independence_deny_passed(ArchConfig {
    independence: vec![IndependenceRule {
        meta: RuleMeta::builder().name("ind").build(),
        modules: vec!["src/a/**".to_owned(), "src/b/**".to_owned()],
        slice_pattern: None,
        ignore_imports: Vec::new(),
        examples: RuleExamples {
            allow: Vec::new(),
            deny: vec![("src/a/x.rs".to_owned(), "src/a/y.rs".to_owned())],
        },
    }],
    ..ArchConfig::default()
})]
#[case::protected_allow_rejected(ArchConfig {
    protected: vec![ProtectedRule {
        meta: RuleMeta::builder().name("p").build(),
        root: "src/auth".to_owned(),
        facade: vec!["src/auth/mod.rs".to_owned()],
        ignore_imports: Vec::new(),
        examples: RuleExamples {
            allow: vec![("src/app/a.rs".to_owned(), "src/auth/internal.rs".to_owned())],
            deny: Vec::new(),
        },
    }],
    ..ArchConfig::default()
})]
#[case::protected_deny_passed(ArchConfig {
    protected: vec![ProtectedRule {
        meta: RuleMeta::builder().name("p").build(),
        root: "src/auth".to_owned(),
        facade: vec!["src/auth/mod.rs".to_owned()],
        ignore_imports: Vec::new(),
        examples: RuleExamples {
            allow: Vec::new(),
            deny: vec![("src/app/a.rs".to_owned(), "src/auth/mod.rs".to_owned())],
        },
    }],
    ..ArchConfig::default()
})]
fn policy_examples_reject_contradictory_rules(#[case] cfg: ArchConfig) {
    assert!(
        validate_policy_examples(&cfg).is_err(),
        "contradictory policy example must fail"
    );
}
