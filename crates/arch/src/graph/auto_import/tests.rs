use std::collections::BTreeMap;

use indoc::indoc;
use kiban_core::plan::AutoImportConfig;
use kiban_index::{FileIndexEntry, IndexConfig, extract_file_entry};
use kiban_syntax::{Parser, lang::Language};

use super::{CanonicalExportIndex, SccReachability, compute_import_specifier, rank_auto_imports};
use crate::{
    config::{ArchConfig, ProtectedRule, RuleExamples, RuleMeta},
    graph::{ModuleGraph, StubEdgeCache},
};

fn build_ts_workspace(
    files: &[(&str, &str)],
) -> (BTreeMap<String, String>, Vec<FileIndexEntry>, ModuleGraph) {
    let mut sources = BTreeMap::new();
    let mut entries = Vec::new();
    let idx_cfg = IndexConfig::default();
    let mut parser = Parser::new();
    let grammar = Language::TypeScript
        .try_grammar()
        .expect("typescript grammar enabled in tests");
    parser.set_language(&grammar).expect("set ts grammar");

    for &(path, body) in files {
        sources.insert(path.to_owned(), body.to_owned());
        let tree = parser.parse(body.as_bytes(), None).expect("parse ts");
        entries.push(extract_file_entry(
            path,
            Language::TypeScript,
            &tree,
            body.as_bytes(),
            &idx_cfg,
        ));
    }
    let mut cache = StubEdgeCache::default();
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut cache);
    (sources, entries, graph)
}

#[test]
fn skips_cyclic_barrel_and_picks_acyclic_direct_module() {
    let (sources, entries, graph) = build_ts_workspace(&[
        ("src/a.ts", "export function entry() { return 1; }\n"),
        ("src/b.ts", "export function Helper() { return 2; }\n"),
        (
            "src/index.ts",
            indoc! {r#"
                export * from "./a";
                export * from "./b";
            "#},
        ),
    ]);

    let exports = CanonicalExportIndex::build_from_sources(&sources, &entries, &graph);
    let result = rank_auto_imports(
        &graph,
        &exports,
        &ArchConfig::default(),
        &AutoImportConfig::default(),
        "src/a.ts",
        "Helper",
    )
    .expect("rank imports");

    assert_eq!(
        result.skipped_cyclic,
        vec!["src/index.ts"],
        "barrel index.ts reaches src/a.ts so it must be skipped"
    );
    let best = result.ranked.first().expect("acyclic direct candidate");
    assert_eq!(best.candidate.module_path, "src/b.ts");
    assert_eq!(best.import_specifier, "./b");
    assert!(!best.candidate.is_barrel);
    assert!(!best.creates_cycle);
}

#[test]
fn protected_boundary_picks_public_facade_entrypoint() {
    let (sources, entries, graph) = build_ts_workspace(&[
        ("src/consumer.ts", "export function main() { return 0; }\n"),
        (
            "src/pkg/internal/b.ts",
            "export function Helper() { return 42; }\n",
        ),
        (
            "src/pkg/index.ts",
            "export { Helper } from \"./internal/b\";\n",
        ),
    ]);

    let arch_cfg = ArchConfig {
        protected: vec![ProtectedRule {
            meta: RuleMeta::builder()
                .name("pkg-facade")
                .because("use public pkg facade")
                .build(),
            root: "src/pkg".to_owned(),
            facade: vec!["src/pkg/index.ts".to_owned()],
            ignore_imports: Vec::new(),
            examples: RuleExamples::default(),
        }],
        ..ArchConfig::default()
    };

    let exports = CanonicalExportIndex::build_from_sources(&sources, &entries, &graph);
    let result = rank_auto_imports(
        &graph,
        &exports,
        &arch_cfg,
        &AutoImportConfig::default(),
        "src/consumer.ts",
        "Helper",
    )
    .expect("rank imports");

    let best = result.ranked.first().expect("best candidate");
    assert_eq!(best.candidate.module_path, "src/pkg/index.ts");
    assert!(best.is_protected_facade);
    assert!(!best.violates_protected);
}

#[test]
fn groups_reexported_aliases_under_canonical_declaring_symbol() {
    let (sources, entries, graph) = build_ts_workspace(&[
        ("src/origin.ts", "export function Helper() { return 1; }\n"),
        (
            "src/reexport.ts",
            "export { Helper as UtilHelper } from \"./origin\";\n",
        ),
        ("src/barrel.ts", "export * from \"./reexport\";\n"),
    ]);

    let exports = CanonicalExportIndex::build_from_sources(&sources, &entries, &graph);
    let group = exports
        .canonical_group_for("src/barrel.ts", "UtilHelper")
        .expect("canonical group found for aliased barrel re-export");
    assert_eq!(group.canonical_declaring_path, "src/origin.ts");
    assert_eq!(group.canonical_name, "Helper");
    assert!(
        group
            .candidates
            .iter()
            .any(|c| c.module_path == "src/origin.ts" && !c.is_barrel)
    );
    assert!(
        group
            .candidates
            .iter()
            .any(|c| c.module_path == "src/barrel.ts" && c.exported_name == "UtilHelper")
    );
}

#[test]
fn explicit_preferred_paths_and_scc_reachability_work() {
    let (sources, entries, graph) = build_ts_workspace(&[
        ("src/app.ts", "export function run() {}\n"),
        ("src/core/b.ts", "export function Helper() {}\n"),
        (
            "src/public/api.ts",
            "export { Helper } from \"../core/b\";\n",
        ),
    ]);

    let scc = SccReachability::from_graph(&graph);
    let api_id = graph.id_for_path("src/public/api.ts").expect("api node");
    let b_id = graph.id_for_path("src/core/b.ts").expect("b node");
    assert!(scc.can_reach(api_id, b_id));
    assert!(!scc.can_reach(b_id, api_id));

    let exports = CanonicalExportIndex::build_from_sources(&sources, &entries, &graph);
    let cfg = AutoImportConfig {
        preferred_paths: vec!["src/public/**".to_owned()],
        ..AutoImportConfig::default()
    };
    let result = rank_auto_imports(
        &graph,
        &exports,
        &ArchConfig::default(),
        &cfg,
        "src/app.ts",
        "Helper",
    )
    .expect("rank");
    assert_eq!(
        result
            .ranked
            .first()
            .map(|c| c.candidate.module_path.as_str()),
        Some("src/public/api.ts")
    );
    assert_eq!(compute_import_specifier("src/sub/a.ts", "src/b.ts"), "../b");
}
