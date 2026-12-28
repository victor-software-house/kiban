use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use kiban_index::{
    ArtifactOverlay, EvidenceSource, FileArtifactOverlay, FileIndexEntry, IndexedSymbol,
    NodeKindsBitset, SearchSlab, SymbolRole, slab::fnv1a_64,
};
use kiban_syntax::lang::{Language, LanguageId};
use rstest::rstest;

use super::{
    DeadSymbolClass, PenaltySignal, ReachabilityConfig, SCIP_ARTIFACT_CONFIDENCE_LIFT,
    analyze_reachability_with_overlay,
    fixes::{CallerArgSite, build_unused_param_fixes},
    is_symbol_address_taken, score_dead_symbol,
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
