use std::{collections::BTreeMap, path::PathBuf};

use indoc::indoc;
use insta::assert_snapshot;
use kiban_core::plan::{ByteEdit, EditPlan, FileEditPlan};

use super::simulate_extract_boundaries;
use crate::config::{ArchConfig, LayerSpec, RuleExamples, RuleMeta};

fn layer_arch_config() -> ArchConfig {
    ArchConfig {
        layers: vec![LayerSpec {
            meta: RuleMeta::builder()
                .name("app-layers")
                .because("core must not depend on cli")
                .build(),
            layers: vec!["src/cli".to_owned(), "src/core".to_owned()],
            container: None,
            ignore_imports: Vec::new(),
            examples: RuleExamples::default(),
        }],
        ..ArchConfig::default()
    }
}

#[test]
fn detects_new_layer_violation_introduced_by_extract_plan() {
    let mut baseline = BTreeMap::new();
    baseline.insert(
        "src/cli/helper.ts".to_owned(),
        indoc! {r#"
            export function formatBanner(): string { return "hi"; }
        "#}
        .to_owned(),
    );
    baseline.insert(
        "src/cli/cmd.ts".to_owned(),
        indoc! {r#"
            import { formatBanner } from "./helper";
            export function run(): string { return formatBanner(); }
        "#}
        .to_owned(),
    );
    baseline.insert(
        "src/core/model.ts".to_owned(),
        indoc! {"
            export const MODEL_VERSION = 1;
        "}
        .to_owned(),
    );

    let edit_plan = EditPlan {
        id: "refactor/extract-to-file".to_owned(),
        summary: "move run into src/core/moved.ts".to_owned(),
        confidence: 0.85,
        files: vec![
            FileEditPlan::new(
                PathBuf::from("src/cli/cmd.ts"),
                baseline.get("src/cli/cmd.ts").expect("cmd.ts"),
                vec![ByteEdit {
                    start: 0,
                    end: baseline.get("src/cli/cmd.ts").expect("cmd.ts").len(),
                    replacement: indoc! {r#"
                        export { run } from "../core/moved";
                    "#}
                    .to_owned(),
                }],
            )
            .expect("source plan"),
            FileEditPlan::new_file(
                PathBuf::from("src/core/moved.ts"),
                indoc! {r#"
                    import { formatBanner } from "../cli/helper";
                    export function run(): string { return formatBanner(); }
                "#}
                .to_owned(),
            ),
        ],
        evidence: Some("tree-sitter".to_owned()),
    };

    let result = simulate_extract_boundaries(&baseline, &edit_plan, &layer_arch_config())
        .expect("simulate boundaries");
    assert!(
        !result.is_clean(),
        "moving cli -> helper call into core must violate app-layers"
    );
    let rendered = result
        .violations
        .iter()
        .map(|d| format!("{} [{}] {}", d.path, d.rule_id, d.message))
        .collect::<Vec<_>>()
        .join("\n");
    assert_snapshot!("extract_layer_violation", rendered);
}

#[test]
fn detects_new_module_cycle_introduced_by_extract_plan() {
    let mut baseline = BTreeMap::new();
    baseline.insert(
        "src/a.ts".to_owned(),
        indoc! {"
            export function alpha(): number { return beta(); }
            export function beta(): number { return 1; }
        "}
        .to_owned(),
    );

    let edit_plan = EditPlan {
        id: "refactor/extract-to-file".to_owned(),
        summary: "move beta with mutual dependency".to_owned(),
        confidence: 0.85,
        files: vec![
            FileEditPlan::new(
                PathBuf::from("src/a.ts"),
                baseline.get("src/a.ts").expect("a.ts"),
                vec![ByteEdit {
                    start: 0,
                    end: baseline.get("src/a.ts").expect("a.ts").len(),
                    replacement: indoc! {r#"
                        import { beta } from "./b";
                        export function alpha(): number { return beta(); }
                    "#}
                    .to_owned(),
                }],
            )
            .expect("a plan"),
            FileEditPlan::new_file(
                PathBuf::from("src/b.ts"),
                indoc! {r#"
                    import { alpha } from "./a";
                    export function beta(): number { return alpha(); }
                "#}
                .to_owned(),
            ),
        ],
        evidence: Some("tree-sitter".to_owned()),
    };

    let result = simulate_extract_boundaries(&baseline, &edit_plan, &ArchConfig::default())
        .expect("simulate cycle");
    assert!(
        !result.new_cycles.is_empty(),
        "mutual imports between a.ts and b.ts must detect a cycle"
    );
    assert!(
        result.violations.iter().any(|d| d.rule_id == "arch/cycle"),
        "cycle diagnostic emitted: {:?}",
        result.violations
    );
}

#[test]
fn allows_clean_downward_extract_plan() {
    let mut baseline = BTreeMap::new();
    baseline.insert(
        "src/cli/cmd.ts".to_owned(),
        indoc! {"
            export function helper(): number { return 42; }
            export function run(): number { return helper(); }
        "}
        .to_owned(),
    );

    let edit_plan = EditPlan {
        id: "refactor/extract-to-file".to_owned(),
        summary: "extract helper down to core".to_owned(),
        confidence: 0.85,
        files: vec![
            FileEditPlan::new(
                PathBuf::from("src/cli/cmd.ts"),
                baseline.get("src/cli/cmd.ts").expect("cmd.ts"),
                vec![ByteEdit {
                    start: 0,
                    end: baseline.get("src/cli/cmd.ts").expect("cmd.ts").len(),
                    replacement: indoc! {r#"
                        import { helper } from "../core/helper";
                        export function run(): number { return helper(); }
                    "#}
                    .to_owned(),
                }],
            )
            .expect("cmd plan"),
            FileEditPlan::new_file(
                PathBuf::from("src/core/helper.ts"),
                indoc! {"
                    export function helper(): number { return 42; }
                "}
                .to_owned(),
            ),
        ],
        evidence: Some("tree-sitter".to_owned()),
    };

    let result = simulate_extract_boundaries(&baseline, &edit_plan, &layer_arch_config())
        .expect("simulate clean move");
    assert!(
        result.is_clean(),
        "cli -> core move must pass cleanly: {:?}",
        result.violations
    );
}
