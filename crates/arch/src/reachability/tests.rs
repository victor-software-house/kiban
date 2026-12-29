use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use indoc::indoc;
use kiban_index::{
    ArtifactOverlay, EvidenceSource, FileArtifactOverlay, FileIndexEntry, IndexConfig,
    IndexedSymbol, NodeKindsBitset, SearchSlab, SymbolRole, extract_file_entry, slab::fnv1a_64,
};
use kiban_syntax::{
    Parser,
    lang::{Language, LanguageId},
};
use rstest::rstest;

use super::{
    DeadSymbolClass, PenaltySignal, ReachabilityClass, ReachabilityConfig,
    SCIP_ARTIFACT_CONFIDENCE_LIFT, analyze_reachability_from_sources,
    analyze_reachability_with_overlay,
    fixes::{CallerArgSite, build_unused_param_fixes},
    is_symbol_address_taken, score_dead_symbol,
    symbol_graph::SymbolGraph,
};
use crate::graph::{ModuleGraph, StubEdgeCache};

#[rstest]
#[case::private_fn_clean(DeadSymbolClass::PrivateFunction, &[], 100)]
#[case::trait_method_suppressed(DeadSymbolClass::PrivateFunction, &[PenaltySignal::TraitMethod], 60)]
#[case::ffi_export_suppressed(DeadSymbolClass::PrivateFunction, &[PenaltySignal::MacroOrFfi], 55)]
#[case::address_taken_suppressed(DeadSymbolClass::PrivateFunction, &[PenaltySignal::AddressTaken], 65)]
#[case::pad_field_suppressed(DeadSymbolClass::PrivateTypeOrConst, &[PenaltySignal::PadField], 45)]
#[case::stub_panic_suppressed(DeadSymbolClass::PrivateFunction, &[PenaltySignal::StubOrPanicBody], 70)]
#[case::unkeyed_literal_suppressed(DeadSymbolClass::PrivateTypeOrConst, &[PenaltySignal::UnkeyedStructLiteral], 70)]
fn confidence_scoring_applies_base_scores_and_penalties(
    #[case] class: DeadSymbolClass,
    #[case] signals: &[PenaltySignal],
    #[case] expected: i32,
) {
    let cfg = ReachabilityConfig::default();
    let (score, steps) = score_dead_symbol(class, signals, &cfg);
    assert_eq!(score, expected, "steps={steps:?}");
    assert_ne!(steps.len(), 0, "scoring must record at least one step");
}

#[test]
fn unused_private_param_produces_dual_edit_plans_snapshot() {
    let decl_src = "fn helper(used: i32, extra: i32) -> i32 { used }\n";
    let caller_src = "fn run() -> i32 { helper(1, 2) + helper(3, 4) }\n";

    let name_start = decl_src.find("extra").expect("extra");
    let name_end = name_start + "extra".len();
    let full_start = decl_src.find(", extra: i32").expect("full param");
    let full_end = full_start + ", extra: i32".len();

    let c1_start = caller_src.find(", 2").expect("arg 1");
    let c2_start = caller_src.find(", 4").expect("arg 2");

    let dual = build_unused_param_fixes(
        "helper",
        "extra",
        "src/lib.rs",
        decl_src,
        (name_start, name_end),
        (full_start, full_end),
        &[
            CallerArgSite {
                path: "src/caller.rs".to_owned(),
                source: caller_src.to_owned(),
                byte_start: c1_start,
                byte_end: c1_start + 3,
            },
            CallerArgSite {
                path: "src/caller.rs".to_owned(),
                source: caller_src.to_owned(),
                byte_start: c2_start,
                byte_end: c2_start + 3,
            },
        ],
    )
    .expect("build dual fixes");

    let combined = [
        "=== UNDERSCORE ===".to_owned(),
        dual.underscore_prefix.combined_diff(),
        "=== REMOVE ===".to_owned(),
        dual.remove_across_callers
            .expect("cross-caller plan")
            .combined_diff(),
    ]
    .join("\n");
    insta::assert_snapshot!("dual_unused_param_fixes", combined);
}

#[rstest]
#[case::direct_ref("let cb = &helper;", "helper", true)]
#[case::spaced_ref("let cb = & helper;", "helper", true)]
#[case::fn_pointer_cast("let cb = helper as fn(i32) -> i32;", "helper", true)]
#[case::prefix_match_ignored("let cb = &helper_x;", "helper", false)]
#[case::logical_and_ignored("if ready && helper() {}", "helper", false)]
#[case::unrelated_fn_cast_ignored("let cb = other as fn(); fn helper() {}", "helper", false)]
#[case::empty_name_ignored("let cb = &helper;", "", false)]
fn address_taken_detection_matches_whole_symbol(
    #[case] source: &str,
    #[case] name: &str,
    #[case] expected: bool,
) {
    assert_eq!(is_symbol_address_taken(source, name), expected);
}

#[test]
fn verified_scip_overlay_lifts_confidence_while_unverified_or_missing_stays_structural() {
    let mut non_empty_nodes = NodeKindsBitset::default();
    non_empty_nodes.insert(1);
    let entries = vec![
        FileIndexEntry {
            path: "src/main.rs".to_owned(),
            lang: LanguageId::Builtin(Language::Rust),
            content_hash: [0; 32],
            stub_hash: [0; 32],
            dup_hash: [0; 32],
            symbols: vec![IndexedSymbol {
                name: "main".to_owned(),
                container: None,
                role: SymbolRole::Function,
                line: 1,
                byte_start: 0,
                byte_end: 12,
                signature_hash: 1,
                signature: "fn main()".to_owned(),
                param_arity: 0,
                is_public: false,
            }],
            imports: Vec::new(),
            supertypes: Vec::new(),
            references: Vec::new(),
            node_ids: non_empty_nodes,
            slab: SearchSlab::default(),
        },
        FileIndexEntry {
            path: "src/orphan.rs".to_owned(),
            lang: LanguageId::Builtin(Language::Rust),
            content_hash: [1; 32],
            stub_hash: [1; 32],
            dup_hash: [1; 32],
            symbols: vec![IndexedSymbol {
                name: "unused_pub".to_owned(),
                container: None,
                role: SymbolRole::Function,
                line: 1,
                byte_start: 0,
                byte_end: 20,
                signature_hash: 2,
                signature: "pub fn unused_pub()".to_owned(),
                param_arity: 0,
                is_public: true,
            }],
            imports: Vec::new(),
            supertypes: Vec::new(),
            references: Vec::new(),
            node_ids: non_empty_nodes,
            slab: SearchSlab::default(),
        },
    ];
    let mut sources = BTreeMap::new();
    sources.insert("src/main.rs".to_owned(), "fn main() {}\n".to_owned());
    sources.insert(
        "src/orphan.rs".to_owned(),
        "pub fn unused_pub() {}\n".to_owned(),
    );
    let mut cache = StubEdgeCache::default();
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut cache);
    let cfg = ReachabilityConfig {
        min_confidence: 75,
        ..ReachabilityConfig::default()
    };

    // Structural-only: orphaned module scores 70 (< 75), so suppressed.
    let structural =
        analyze_reachability_with_overlay(Path::new("."), &entries, &graph, &cfg, None);
    assert!(
        structural.findings.is_empty(),
        "structural score 70 stays below min_confidence 75"
    );

    // Verified overlay lifts orphaned module from 70 to 90 (>= 75).
    let mut overlay = ArtifactOverlay::new();
    overlay.files.insert(
        "src/orphan.rs".to_owned(),
        FileArtifactOverlay {
            source: EvidenceSource::ScipArtifact,
            confidence_verified: true,
            defined_symbols: BTreeSet::new(),
            referenced_symbols: BTreeSet::new(),
            supertypes: BTreeSet::new(),
        },
    );
    let upgraded =
        analyze_reachability_with_overlay(Path::new("."), &entries, &graph, &cfg, Some(&overlay));
    assert_eq!(
        upgraded.findings.len(),
        1,
        "verified overlay surfaces finding"
    );
    assert_eq!(
        upgraded.findings[0].confidence,
        70 + SCIP_ARTIFACT_CONFIDENCE_LIFT,
        "confidence lifted by SCIP_ARTIFACT_CONFIDENCE_LIFT"
    );
    assert!(
        upgraded.findings[0].explain.iter().any(
            |s| s.label == "evidence:scip_artifact" && s.delta == SCIP_ARTIFACT_CONFIDENCE_LIFT
        ),
        "explain trace records scip lift"
    );
}

fn synth_fn_symbol(name: &str, line: usize, start: usize, end: usize, hash: u64) -> IndexedSymbol {
    IndexedSymbol {
        name: name.to_owned(),
        container: None,
        role: SymbolRole::Function,
        line,
        byte_start: start,
        byte_end: end,
        signature_hash: hash,
        signature: format!("fn {name}()"),
        param_arity: 0,
        is_public: false,
    }
}

fn synth_file_entry(
    path: &str,
    hash_byte: u8,
    symbols: Vec<IndexedSymbol>,
    imports: Vec<String>,
    references: Vec<String>,
) -> FileIndexEntry {
    let mut non_empty_nodes = NodeKindsBitset::default();
    non_empty_nodes.insert(1);
    FileIndexEntry {
        path: path.to_owned(),
        lang: LanguageId::Builtin(Language::Rust),
        content_hash: [hash_byte; 32],
        stub_hash: [hash_byte; 32],
        dup_hash: [hash_byte; 32],
        symbols,
        imports,
        supertypes: Vec::new(),
        references,
        node_ids: non_empty_nodes,
        slab: SearchSlab::default(),
    }
}

fn record_overlay_file(overlay: &mut ArtifactOverlay, path: &str, syms: &[(&str, &str)]) {
    let mut defined_symbols = BTreeSet::new();
    for &(canonical, short) in syms {
        defined_symbols.insert(canonical.to_owned());
        defined_symbols.insert(short.to_owned());
        overlay
            .symbol_to_files
            .entry(fnv1a_64(canonical.as_bytes()))
            .or_default()
            .insert(path.to_owned());
    }
    overlay.files.insert(
        path.to_owned(),
        FileArtifactOverlay {
            source: EvidenceSource::ScipArtifact,
            confidence_verified: true,
            defined_symbols,
            referenced_symbols: BTreeSet::new(),
            supertypes: BTreeSet::new(),
        },
    );
}

#[test]
fn overlay_reference_edges_skip_same_file_recursion_and_external_short_names() {
    let main_src = "mod app; mod util; fn main() { app::run(); }\n";
    let app_src = "pub fn run() {} fn dead_recurse() { dead_recurse(); }\n";
    let util_src = "fn clone() {} fn live_helper() {}\n";
    let entries = vec![
        synth_file_entry(
            "src/main.rs",
            1,
            vec![synth_fn_symbol("main", 1, 19, main_src.len(), 1)],
            vec!["crate::app".to_owned(), "crate::util".to_owned()],
            vec!["run".to_owned()],
        ),
        synth_file_entry(
            "src/app.rs",
            2,
            vec![
                synth_fn_symbol("run", 1, 0, 15, 2),
                synth_fn_symbol("dead_recurse", 1, 16, app_src.len(), 3),
            ],
            Vec::new(),
            Vec::new(),
        ),
        synth_file_entry(
            "src/util.rs",
            3,
            vec![
                synth_fn_symbol("clone", 1, 0, 13, 4),
                synth_fn_symbol("live_helper", 1, 14, util_src.len(), 5),
            ],
            Vec::new(),
            Vec::new(),
        ),
    ];
    let mut sources = BTreeMap::new();
    sources.insert("src/main.rs".to_owned(), main_src.to_owned());
    sources.insert("src/app.rs".to_owned(), app_src.to_owned());
    sources.insert("src/util.rs".to_owned(), util_src.to_owned());
    let mut cache = StubEdgeCache::default();
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut cache);
    let cfg = ReachabilityConfig {
        min_confidence: 75,
        ..ReachabilityConfig::default()
    };

    let run_sym = "scip-rs cargo app 0.1.0 app/run().";
    let recurse_sym = "scip-rs cargo app 0.1.0 app/dead_recurse().";
    let local_clone_sym = "scip-rs cargo app 0.1.0 util/clone().";
    let external_clone_sym = "scip-rs cargo std 1.0.0 core/clone/Clone#clone().";
    let live_sym = "scip-rs cargo app 0.1.0 util/live_helper().";

    let mut overlay = ArtifactOverlay::new();
    record_overlay_file(
        &mut overlay,
        "src/app.rs",
        &[(run_sym, "run"), (recurse_sym, "dead_recurse")],
    );
    record_overlay_file(
        &mut overlay,
        "src/util.rs",
        &[(local_clone_sym, "clone"), (live_sym, "live_helper")],
    );

    // Check cross-file calls, self calls, std calls, and dup edges.
    overlay.reference_edges.extend([
        ("src/main.rs".to_owned(), run_sym.to_owned()),
        ("src/app.rs".to_owned(), recurse_sym.to_owned()),
        ("src/app.rs".to_owned(), recurse_sym.to_owned()),
        ("src/app.rs".to_owned(), external_clone_sym.to_owned()),
        ("src/app.rs".to_owned(), live_sym.to_owned()),
        ("src/app.rs".to_owned(), live_sym.to_owned()),
    ]);

    let report =
        analyze_reachability_with_overlay(Path::new("."), &entries, &graph, &cfg, Some(&overlay));
    let dead_names: BTreeSet<&str> = report
        .findings
        .iter()
        .map(|finding| finding.symbol.as_str())
        .collect();
    assert_eq!(
        dead_names,
        BTreeSet::from(["clone", "dead_recurse"]),
        "same-file recursive `dead_recurse` and local `clone` stay dead while cross-file `live_helper` is reachable"
    );
}

fn parse_file_entry(lang: Language, path: &str, src: &str) -> FileIndexEntry {
    let mut parser = Parser::new();
    parser.set_language(&lang.grammar()).expect("grammar");
    let tree = parser.parse(src, None).expect("parse");
    extract_file_entry(path, lang, &tree, src.as_bytes(), &IndexConfig::default())
}

#[rstest]
#[case::cfg_test_module(
    indoc! {"
        pub fn prod_entry() {}
        fn test_only_support() {}
        fn dead_prod_fn() {}
        #[cfg(test)]
        mod tests {
            fn local_fixture() {}
            #[test]
            fn uses_test_only() { local_fixture(); super::test_only_support(); }
        }
    "},
    &[
        ("test_only_support", ReachabilityClass::UsedOnlyByTests),
        ("dead_prod_fn", ReachabilityClass::Unused),
    ]
)]
#[case::standalone_test_fn(
    indoc! {"
        pub fn prod_entry() {}
        fn test_only_support() {}
        #[test]
        fn standalone_check() { test_only_support(); }
    "},
    &[("test_only_support", ReachabilityClass::UsedOnlyByTests)]
)]
#[case::dead_prod_fn_right_after_cfg_test_item_stays_production(
    indoc! {"
        pub fn prod_entry() {}
        #[cfg(test)]
        mod tests;

        fn dead_after_cfg_test() {}
    "},
    &[("dead_after_cfg_test", ReachabilityClass::Unused)]
)]
fn inline_rust_tests_are_not_flagged_while_test_only_prod_fns_are(
    #[case] service_src: &str,
    #[case] expected: &[(&str, ReachabilityClass)],
) {
    let main_src = "mod service; fn main() { service::prod_entry(); }\n";
    let sources = BTreeMap::from([
        ("src/main.rs".to_owned(), main_src.to_owned()),
        ("src/service.rs".to_owned(), service_src.to_owned()),
    ]);
    let entries = vec![
        parse_file_entry(Language::Rust, "src/main.rs", main_src),
        parse_file_entry(Language::Rust, "src/service.rs", service_src),
    ];
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut StubEdgeCache::default());
    let cfg = ReachabilityConfig::default();
    let report = analyze_reachability_from_sources(&sources, &entries, &graph, &cfg, None);
    let actual: BTreeSet<_> = report
        .findings
        .iter()
        .map(|f| (f.symbol.as_str(), f.class))
        .collect();
    assert_eq!(
        actual,
        expected.iter().copied().collect(),
        "findings={:?}",
        report.findings
    );
}

#[rstest]
#[case::library_package_exports_are_prod_roots(
    &[(
        "pkg/mylib/api.go",
        indoc! {"
            package /* inline comment */ mylib
            func PublicApi() { usedSupport() }
            func usedSupport() {}
            func deadSupport() {}
        "},
    )],
    80,
    &["deadSupport"]
)]
#[case::main_package_does_not_treat_exports_as_library_roots(
    &[(
        "main.go",
        indoc! {"
            package main
            func main() { liveWork() }
            func liveWork() {}
            func UnusedExported() { orphanedInternal() }
            func orphanedInternal() {}
        "},
    )],
    50,
    &["UnusedExported", "orphanedInternal"]
)]
#[case::internal_go_package_stays_checked(
    &[
        (
            "pkg/mylib/api.go",
            indoc! {r#"
                package mylib
                import "example.com/demo/internal/secret"
                func PublicApi() { secret.UsedSecret() }
            "#},
        ),
        (
            "internal/secret/api.go",
            indoc! {"
                package secret
                func UsedSecret() {}
                func DeadSecret() { deadSecretSupport() }
                func deadSecretSupport() {}
            "},
        ),
    ],
    50,
    &["DeadSecret", "deadSecretSupport"]
)]
fn go_library_exports_are_prod_roots_while_main_and_internal_stay_checked(
    #[case] go_files: &[(&str, &str)],
    #[case] min_confidence: i32,
    #[case] expected_dead: &[&str],
) {
    let mut sources =
        BTreeMap::from([("go.mod".to_owned(), "module example.com/demo\n".to_owned())]);
    let mut entries = Vec::with_capacity(go_files.len());
    for &(path, src) in go_files {
        sources.insert(path.to_owned(), src.to_owned());
        entries.push(parse_file_entry(Language::Go, path, src));
    }
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut StubEdgeCache::default());
    let cfg = ReachabilityConfig {
        min_confidence,
        ..ReachabilityConfig::default()
    };
    let report = analyze_reachability_from_sources(&sources, &entries, &graph, &cfg, None);
    let actual: BTreeSet<&str> = report.findings.iter().map(|f| f.symbol.as_str()).collect();
    let want: BTreeSet<&str> = expected_dead.iter().copied().collect();
    assert_eq!(actual, want, "findings={:?}", report.findings);
}

#[test]
fn main_immediately_after_cfg_test_mod_decl_remains_prod_root() {
    let main_src = indoc! {"
        mod service;
        #[cfg(test)]
        mod tests;

        fn main() {
            service::live_helper();
        }
    "};
    let service_src = indoc! {"
        pub fn live_helper() {}
        fn dead_helper() {}
    "};
    let sources = BTreeMap::from([
        ("src/main.rs".to_owned(), main_src.to_owned()),
        ("src/service.rs".to_owned(), service_src.to_owned()),
    ]);
    let entries = vec![
        parse_file_entry(Language::Rust, "src/main.rs", main_src),
        parse_file_entry(Language::Rust, "src/service.rs", service_src),
    ];
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut StubEdgeCache::default());
    let report = analyze_reachability_from_sources(
        &sources,
        &entries,
        &graph,
        &ReachabilityConfig::default(),
        None,
    );
    let actual: BTreeSet<_> = report
        .findings
        .iter()
        .map(|f| (f.symbol.as_str(), f.class))
        .collect();
    assert_eq!(
        actual,
        BTreeSet::from([("dead_helper", ReachabilityClass::Unused)]),
        "findings={:?}",
        report.findings
    );
}

#[test]
fn implementing_class_methods_and_cfg_doc_comments_retain_penalties() {
    let ts_src = indoc! {"
        interface Runner { run(): void; }
        class ImplRunner implements Runner {
          run() {}
        }
        class PlainRunner {
          deadMethod() {}
        }
    "};
    let rust_src = indoc! {r#"
        pub fn prod_entry() {}
        #[cfg(feature = "extra")]
        /// Example: let x = build();
        fn cfg_gated_helper() {}
        fn plain_dead() {}
    "#};
    let sources = BTreeMap::from([
        ("src/service.rs".to_owned(), rust_src.to_owned()),
        ("src/runner.ts".to_owned(), ts_src.to_owned()),
    ]);
    let entries = vec![
        parse_file_entry(Language::Rust, "src/service.rs", rust_src),
        parse_file_entry(Language::TypeScript, "src/runner.ts", ts_src),
    ];
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut StubEdgeCache::default());
    let sym_graph = SymbolGraph::build(&sources, &entries, &graph, None, None);
    let penalties_by_name: BTreeMap<&str, &[PenaltySignal]> = sym_graph
        .nodes
        .iter()
        .map(|node| (node.symbol.name.as_str(), node.penalties.as_slice()))
        .collect();
    assert_eq!(
        penalties_by_name.get("run").copied(),
        Some(&[PenaltySignal::TraitMethod][..]),
        "penalties={penalties_by_name:?}"
    );
    assert_eq!(
        penalties_by_name.get("deadMethod").copied(),
        Some(&[][..]),
        "penalties={penalties_by_name:?}"
    );
    assert_eq!(
        penalties_by_name.get("cfg_gated_helper").copied(),
        Some(&[PenaltySignal::CfgFlag][..]),
        "penalties={penalties_by_name:?}"
    );
    assert_eq!(
        penalties_by_name.get("plain_dead").copied(),
        Some(&[][..]),
        "penalties={penalties_by_name:?}"
    );
}

#[rstest]
#[case::generic_object_base_with_implements(
    indoc! {"
        class Runner extends Base<{ id: string }> implements Job {
          execute() {}
        }
    "},
    "execute",
    &[PenaltySignal::TraitMethod]
)]
#[case::generic_type_param_object_with_implements(
    indoc! {"
        class Runner<T extends { id: string }> implements Job {
          execute() {}
        }
    "},
    "execute",
    &[PenaltySignal::TraitMethod]
)]
#[case::multiline_header_implements(
    indoc! {"
        class Runner
          extends Base<{ id: string }>
          implements Job
        {
          execute() {}
        }
    "},
    "execute",
    &[PenaltySignal::TraitMethod]
)]
#[case::generic_object_base_without_implements(
    indoc! {"
        class Runner extends Base<{ id: string }> {
          execute() {}
        }
    "},
    "execute",
    &[]
)]
fn ts_class_heritage_detects_implements_with_inline_generics(
    #[case] ts_src: &str,
    #[case] method: &str,
    #[case] expected: &[PenaltySignal],
) {
    let sources = BTreeMap::from([("src/runner.ts".to_owned(), ts_src.to_owned())]);
    let entries = vec![parse_file_entry(
        Language::TypeScript,
        "src/runner.ts",
        ts_src,
    )];
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut StubEdgeCache::default());
    let sym_graph = SymbolGraph::build(&sources, &entries, &graph, None, None);
    let actual = sym_graph
        .nodes
        .iter()
        .find(|node| node.symbol.name == method)
        .map(|node| node.penalties.as_slice());
    assert_eq!(actual, Some(expected));
}

#[rstest]
#[case::shebang_script(
    Language::Python,
    "scripts/tool.py",
    indoc! {"
        #!/usr/bin/env python3
        def run():
            return 1
    "},
    true
)]
#[case::main_guard_script(
    Language::Python,
    "scripts/cli.py",
    indoc! {r#"
        def run():
            return 1

        if __name__ == "__main__":
            run()
    "#},
    true
)]
#[case::setup_py(
    Language::Python,
    "setup.py",
    indoc! {"
        def configure():
            return 1
    "},
    true
)]
#[case::plain_library_module(
    Language::Python,
    "pkg/orphan.py",
    indoc! {"
        def helper():
            return 1
    "},
    false
)]
#[case::rust_inner_attribute_not_shebang(
    Language::Rust,
    "src/orphan.rs",
    indoc! {"
        #![allow(dead_code)]
        fn helper() -> i32 { 1 }
    "},
    false
)]
#[case::rust_shebang_script(
    Language::Rust,
    "scripts/run.rs",
    indoc! {"
        #!/usr/bin/env rust-script
        fn helper() -> i32 { 1 }
    "},
    true
)]
fn python_script_entry_points_register_as_root_modules(
    #[case] lang: Language,
    #[case] rel_path: &str,
    #[case] src: &str,
    #[case] expected_root: bool,
) {
    let sources = BTreeMap::from([(rel_path.to_owned(), src.to_owned())]);
    let entries = vec![parse_file_entry(lang, rel_path, src)];
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut StubEdgeCache::default());
    let sym_graph = SymbolGraph::build(&sources, &entries, &graph, None, None);
    assert_eq!(
        sym_graph.root_module_paths.contains(rel_path),
        expected_root
    );
}
