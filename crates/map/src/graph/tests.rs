use indoc::indoc;
use kiban_index::{IndexConfig, WorkspaceIndex, extract_file_entry};
use kiban_syntax::{Parser, lang::Language};

use super::{
    CsrGraph, ReferenceGraph, file_module_key, personalized_pagerank, suggest_hoist_module,
};
use crate::config::MapConfig;

fn parse_and_insert(index: &mut WorkspaceIndex, path: &str, src: &str) {
    let mut parser = Parser::new();
    parser
        .set_language(&Language::Rust.grammar())
        .expect("rust grammar");
    let tree = parser.parse(src, None).expect("parse rust");
    let entry = extract_file_entry(
        path,
        Language::Rust,
        &tree,
        src.as_bytes(),
        &IndexConfig::default(),
    );
    let _ = index.upsert_entry(entry);
}

#[test]
fn pagerank_converges_and_focus_boosts_linked_targets() {
    let mut index = WorkspaceIndex::new();
    parse_and_insert(
        &mut index,
        "crates/core/src/io.rs",
        "pub fn atomic_write_bytes(path: &str) {}",
    );
    parse_and_insert(
        &mut index,
        "crates/engine/src/rules.rs",
        r#"use crate::io::atomic_write_bytes; pub fn run_rules() { atomic_write_bytes("a"); }"#,
    );
    parse_and_insert(
        &mut index,
        "crates/unrelated/src/other.rs",
        "pub fn unrelated_work() {}",
    );

    let cfg = MapConfig::default();
    let graph = ReferenceGraph::build(&index, &cfg, &[]);
    let ranked = graph.rank_files(&cfg, &["crates/engine/src/rules.rs".to_owned()]);

    let io_pos = ranked
        .iter()
        .position(|r| r.path == "crates/core/src/io.rs")
        .expect("io ranked");
    let other_pos = ranked
        .iter()
        .position(|r| r.path == "crates/unrelated/src/other.rs")
        .expect("other ranked");
    assert!(
        io_pos < other_pos,
        "referenced target of focused file must outrank unrelated file"
    );
}

#[test]
fn multi_definer_symbol_gets_identical_sqrt_scale_regardless_of_order() {
    let mut idx_a = WorkspaceIndex::new();
    let mut idx_b = WorkspaceIndex::new();

    let def1 = ("crates/a/src/d1.rs", "pub fn shared_token_parser() {}");
    let def2 = ("crates/b/src/d2.rs", "pub fn shared_token_parser() {}");
    let def3 = ("crates/c/src/d3.rs", "pub fn shared_token_parser() {}");

    for (p, s) in [def1, def2, def3] {
        parse_and_insert(&mut idx_a, p, s);
    }
    for (p, s) in [def3, def1, def2] {
        parse_and_insert(&mut idx_b, p, s);
    }
    for i in 0..10 {
        let path = format!("crates/app/src/c{i}.rs");
        let src = format!("pub fn call_site_{i}() {{ shared_token_parser(); }}");
        parse_and_insert(&mut idx_a, &path, &src);
        parse_and_insert(&mut idx_b, &path, &src);
    }

    let cfg = MapConfig::default();
    let ga = ReferenceGraph::build(&idx_a, &cfg, &[]);
    let gb = ReferenceGraph::build(&idx_b, &cfg, &[]);

    assert_eq!(
        ga.csr.weights, gb.csr.weights,
        "edge weights must stay identical across definer insertion orders"
    );
    // Every definer edge from one caller gets the same weight.
    let caller_idx = ga
        .files
        .iter()
        .position(|f| f.path == "crates/app/src/c0.rs")
        .expect("caller present");
    let (_, ws) = ga.csr.neighbors(caller_idx);
    assert_eq!(ws.len(), 3, "caller links to all three definers");
    let first = ws.first().copied().unwrap_or(0.0);
    for &w in ws {
        assert!(
            (w - first).abs() < 1e-9,
            "every definer edge must receive identical sqrt(num_refs) scale"
        );
    }
}

#[test]
fn csr_dangling_nodes_preserve_probability_mass_and_hoist_picks_lowest_shared() {
    let csr = CsrGraph::from_edges(3, &[(0, 1, 2.0), (0, 2, 1.0)]);
    let scores = personalized_pagerank(&csr, &[0], &MapConfig::default());
    let sum: f64 = scores.iter().sum();
    assert!(
        (sum - 1.0).abs() < 1e-6,
        "PageRank mass must sum to 1.0 with dangling nodes, got {sum}"
    );
    assert_eq!(
        file_module_key("crates/engine/src/rules/rust.rs"),
        "crates/engine",
        "crate module key extracted"
    );

    let edges = vec![
        ("crates/cli".to_owned(), "crates/engine".to_owned()),
        ("crates/engine".to_owned(), "crates/core".to_owned()),
        ("crates/cli".to_owned(), "crates/core".to_owned()),
        ("crates/luau".to_owned(), "crates/core".to_owned()),
    ];
    let hoist = suggest_hoist_module(
        &["crates/engine".to_owned(), "crates/luau".to_owned()],
        &edges,
    );
    assert_eq!(
        hoist.as_deref(),
        Some("crates/core"),
        "lowest shared non-cyclic crate selected for hoisting"
    );
}

#[test]
fn blast_radius_respects_visibility_language_and_overdefined_symbols() {
    let mut index = WorkspaceIndex::new();
    parse_and_insert(
        &mut index,
        "crates/engine/src/hygiene.rs",
        indoc! {"
            fn emit_diag() {}
            pub fn new() {}
        "},
    );
    parse_and_insert(
        &mut index,
        "crates/engine/src/rules.rs",
        indoc! {"
            pub fn run_engine_rules() { emit_diag(); }
            pub fn new() {}
        "},
    );
    // Unrelated crate defines its own `new()` and mentions `emit_diag()`
    // without visibility.
    parse_and_insert(
        &mut index,
        "crates/arch/src/other.rs",
        "pub fn unrelated_arch() { new(); emit_diag(); }",
    );

    // Luau config file mentioning `run_engine_rules` must never link to Rust
    // files.
    let mut luau_parser = Parser::new();
    luau_parser
        .set_language(&Language::Luau.grammar())
        .expect("luau grammar");
    let luau_src = "local x = run_engine_rules()\n";
    let luau_tree = luau_parser.parse(luau_src, None).expect("parse luau");
    let _ = index.upsert_entry(extract_file_entry(
        ".kiban/init.luau",
        Language::Luau,
        &luau_tree,
        luau_src.as_bytes(),
        &IndexConfig::default(),
    ));

    let graph = ReferenceGraph::build(&index, &MapConfig::default(), &[]);
    let report = graph.blast_radius("crates/engine/src/hygiene.rs", "emit_diag", 3);

    assert_eq!(
        report.direct_callers,
        vec!["crates/engine/src/rules.rs".to_owned()],
        "private symbol blast radius stays within its crate"
    );
    assert!(
        report.indirect_callers.is_empty(),
        "unrelated crates and Luau files must not leak into indirect callers: {:?}",
        report.indirect_callers
    );
}
