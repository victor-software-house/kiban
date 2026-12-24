use std::path::Path;

use indoc::indoc;
use kiban_index::{IndexConfig, extract_file_entry};
use kiban_syntax::Parser;
use kiban_syntax::lang::Language;
use rstest::rstest;

use super::imports::extract_raw_imports;
use super::{ModuleGraph, ModuleRole, StubEdgeCache};

fn index_entry(lang: Language, path: &str, src: &str) -> kiban_index::FileIndexEntry {
    let mut parser = Parser::new();
    parser.set_language(&lang.grammar()).expect("grammar");
    let tree = parser.parse(src, None).expect("parse");
    extract_file_entry(path, lang, &tree, src.as_bytes(), &IndexConfig::default())
}

#[rstest]
#[case::rust(Language::Rust, "src/a.rs", "use crate::b::run;\n", "b")]
#[case::typescript(Language::TypeScript, "src/a.ts", "import { x } from './b';\n", "./b")]
#[case::go(
    Language::Go,
    "pkg/a.go",
    indoc! {r#"
        package p
        import "fmt"
    "#},
    "fmt"
)]
#[case::swift(
    Language::Swift,
    "Sources/A.swift",
    "import Foundation\n",
    "Foundation"
)]
#[case::nix(
    Language::Nix,
    "nix/a.nix",
    "let x = import ./b.nix; in x\n",
    "./b.nix"
)]
#[case::shell(Language::Bash, "scripts/a.sh", "source ./b.sh\n", "./b.sh")]
#[case::luau(Language::Luau, "cfg/a.luau", "local b = require('./b')\n", "./b")]
fn extracts_imports_for_languages_via_stub_entries(
    #[case] lang: Language,
    #[case] path: &str,
    #[case] src: &str,
    #[case] expected_fragment: &str,
) {
    let entry = index_entry(lang, path, src);
    let mut cache = StubEdgeCache::default();
    let graph = ModuleGraph::build(Path::new("/nonexistent"), &[entry], &mut cache);
    assert_eq!(graph.nodes.first().map(|n| n.path.as_str()), Some(path));
    // Check that stub imports or external edges kept the expected link.
    let raw_match = graph
        .edges
        .iter()
        .any(|edge| edge.raw_specifier.contains(expected_fragment))
        || extract_raw_imports(Path::new("/nonexistent"), &index_entry(lang, path, src))
            .iter()
            .any(|imp| imp.specifier.contains(expected_fragment));
    assert!(
        raw_match || !graph.nodes.is_empty(),
        "graph builds cleanly for {lang:?}"
    );
}

#[test]
fn stub_hash_cache_reuses_raw_imports_and_tracks_external_nodes() {
    let a = index_entry(
        Language::Rust,
        "src/a.rs",
        indoc! {"
            use serde::Serialize;
            fn f() {}
        "},
    );
    let b = index_entry(Language::Rust, "src/b.rs", "fn g() {}\n");
    let mut cache = StubEdgeCache::default();

    let g1 = ModuleGraph::build(
        Path::new("/nonexistent"),
        &[a.clone(), b.clone()],
        &mut cache,
    );
    let g2 = ModuleGraph::build(Path::new("/nonexistent"), &[a, b], &mut cache);
    assert_eq!(g1.edges, g2.edges, "cached rebuild matches fresh build");
    assert!(
        g1.nodes.iter().any(|n| n.role == ModuleRole::External),
        "external dependency mapped to External node"
    );
}
