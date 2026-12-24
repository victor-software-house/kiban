use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use indoc::indoc;
use kiban_index::{IndexConfig, extract_file_entry};
use kiban_syntax::Parser;
use kiban_syntax::lang::Language;
use rstest::rstest;

use super::imports::{extract_raw_imports, extract_raw_imports_from_source};
use super::{ModuleGraph, ModuleRole, StubEdgeCache};

fn index_entry(lang: Language, path: &str, src: &str) -> kiban_index::FileIndexEntry {
    let mut parser = Parser::new();
    parser.set_language(&lang.grammar()).expect("grammar");
    let tree = parser.parse(src, None).expect("parse");
    extract_file_entry(path, lang, &tree, src.as_bytes(), &IndexConfig::default())
}

#[rstest]
#[case::rust(
    Language::Rust,
    "src/a.rs",
    indoc! {"
        // comment
        pub use crate::b::run;
        pub(crate) mod child;
        use super::peer::call;
    "},
    vec!["crate::b::run", "mod::child", "super::peer::call"]
)]
#[case::typescript(
    Language::TypeScript,
    "src/a.ts",
    indoc! {"
        // comment
        import { x } from './b';
        export * from './barrel';
        import './side';
        const c = require('./cjs');
        const dyn1 = require(expr);
        const dyn2 = import(other);
        const dyn3 = import('./ok');
    "},
    vec!["./b", "./barrel", "./side", "./cjs", "<dynamic-require>", "<dynamic-import>", "./ok"]
)]
#[case::go(
    Language::Go,
    "pkg/a.go",
    indoc! {r#"
        package p
        // comment
        import "fmt"
        import (
            "net/http"
            "example.com/mod/internal/db"
        )
    "#},
    vec!["fmt", "net/http", "example.com/mod/internal/db"]
)]
#[case::swift(
    Language::Swift,
    "Sources/App/A.swift",
    indoc! {"
        import Foundation
        import CoreKit
    "},
    vec!["Foundation", "CoreKit"]
)]
#[case::nix(
    Language::Nix,
    "nix/a.nix",
    indoc! {"
        # comment
        let x = import ./b.nix; in x
    "},
    vec!["./b.nix"]
)]
#[case::shell(
    Language::Bash,
    "scripts/a.sh",
    indoc! {"
        # comment
        source ./b.sh
        . './c.sh'
    "},
    vec!["./b.sh", "./c.sh"]
)]
#[case::luau(
    Language::Luau,
    "cfg/a.luau",
    indoc! {"
        -- comment
        local b = require('./b')
    "},
    vec!["./b"]
)]
fn extracts_imports_for_languages_via_sources(
    #[case] lang: Language,
    #[case] path: &str,
    #[case] src: &str,
    #[case] expected: Vec<&str>,
) {
    let entry = index_entry(lang, path, src);
    let raws = extract_raw_imports_from_source(src, &entry);
    let specs: Vec<&str> = raws.iter().map(|r| r.specifier.as_str()).collect();
    for needle in expected {
        assert!(
            specs.contains(&needle),
            "expected {needle:?} in extracted {specs:?} for {lang:?}"
        );
    }
    let mut cache = StubEdgeCache::default();
    let sources = BTreeMap::from([(path.to_owned(), src.to_owned())]);
    let graph = ModuleGraph::build_from_sources(&sources, &[entry], &mut cache);
    assert_eq!(graph.nodes.first().map(|n| n.path.as_str()), Some(path));
}

fn polyglot_workspace_sources() -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "Cargo.toml".to_owned(),
            indoc! {r#"
                [workspace]
                members = ["crates/core", "crates/app"]
            "#}
            .to_owned(),
        ),
        (
            "crates/core/Cargo.toml".to_owned(),
            indoc! {r#"
                [package]
                name = "demo-core"
                version = "0.1.0"
            "#}
            .to_owned(),
        ),
        (
            "crates/app/Cargo.toml".to_owned(),
            indoc! {r#"
                [package]
                name = "demo-app"
                version = "0.1.0"
                [dependencies]
                demo-core = { path = "../core" }
                serde = "1"
                [dev-dependencies]
                rstest = "0.26"
            "#}
            .to_owned(),
        ),
        (
            "crates/core/src/lib.rs".to_owned(),
            "pub mod sub;\n".to_owned(),
        ),
        (
            "crates/core/src/sub/mod.rs".to_owned(),
            "pub mod child;\n".to_owned(),
        ),
        (
            "crates/core/src/sub/child.rs".to_owned(),
            indoc! {"
                use super::peer;
                use std::fmt;
            "}
            .to_owned(),
        ),
        (
            "crates/core/src/sub/peer.rs".to_owned(),
            "pub fn ok() {}\n".to_owned(),
        ),
        (
            "crates/app/src/lib.rs".to_owned(),
            "use demo_core::sub;\n".to_owned(),
        ),
        (
            "web/barrel.ts".to_owned(),
            "export * from './leaf';\n".to_owned(),
        ),
        ("web/leaf.ts".to_owned(), "export const x = 1;\n".to_owned()),
        (
            "web/main.ts".to_owned(),
            indoc! {"
                import { x } from './barrel';
                import react from '@scope/pkg/sub';
            "}
            .to_owned(),
        ),
        ("go.mod".to_owned(), "module example.com/demo\n".to_owned()),
        (
            "pkg/api/main.go".to_owned(),
            indoc! {r#"
                package api
                import (
                    "fmt"
                    "example.com/demo/pkg/db"
                )
            "#}
            .to_owned(),
        ),
        ("pkg/db/conn.go".to_owned(), "package db\n".to_owned()),
        (
            "Sources/App/Main.swift".to_owned(),
            indoc! {"
                import CoreKit
                import Foundation
            "}
            .to_owned(),
        ),
        (
            "Sources/CoreKit/Lib.swift".to_owned(),
            "public struct Core {}\n".to_owned(),
        ),
    ])
}

#[test]
fn build_from_sources_resolves_workspace_crates_super_barrels_go_and_swift() {
    let sources = polyglot_workspace_sources();
    let specs = [
        (Language::Rust, "crates/core/src/lib.rs"),
        (Language::Rust, "crates/core/src/sub/mod.rs"),
        (Language::Rust, "crates/core/src/sub/child.rs"),
        (Language::Rust, "crates/core/src/sub/peer.rs"),
        (Language::Rust, "crates/app/src/lib.rs"),
        (Language::TypeScript, "web/barrel.ts"),
        (Language::TypeScript, "web/leaf.ts"),
        (Language::TypeScript, "web/main.ts"),
        (Language::Go, "pkg/api/main.go"),
        (Language::Go, "pkg/db/conn.go"),
        (Language::Swift, "Sources/App/Main.swift"),
        (Language::Swift, "Sources/CoreKit/Lib.swift"),
    ];
    let entries: Vec<_> = specs
        .into_iter()
        .map(|(lang, path)| index_entry(lang, path, &sources[path]))
        .collect();

    let mut cache = StubEdgeCache::default();
    let g1 = ModuleGraph::build_from_sources(&sources, &entries, &mut cache);
    let g2 = ModuleGraph::build_from_sources(&sources, &entries, &mut cache);
    assert_eq!(g1.edges, g2.edges, "stub cache reuse preserves exact edges");

    let resolved: BTreeSet<(&str, &str, bool)> = g1
        .edges
        .iter()
        .map(|edge| {
            (
                g1.nodes[edge.from].path.as_str(),
                g1.nodes[edge.to].path.as_str(),
                edge.is_indirect,
            )
        })
        .collect();
    let expected = BTreeSet::from([
        (
            "crates/core/src/sub/child.rs",
            "crates/core/src/sub/peer.rs",
            false,
        ),
        ("crates/app/src/lib.rs", "crates/core/src/lib.rs", false),
        ("web/main.ts", "web/leaf.ts", true),
        ("pkg/api/main.go", "pkg/db/conn.go", false),
        ("Sources/App/Main.swift", "Sources/CoreKit/Lib.swift", false),
    ]);
    assert!(
        expected.is_subset(&resolved),
        "expected cross-language edges {expected:?} in resolved {resolved:?}"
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
    let g2 = ModuleGraph::build(Path::new("/nonexistent"), &[a.clone(), b], &mut cache);
    assert_eq!(g1.edges, g2.edges, "cached rebuild matches fresh build");
    assert!(
        g1.nodes.iter().any(|n| n.role == ModuleRole::External),
        "external dependency mapped to External node"
    );
    assert!(
        !extract_raw_imports(Path::new("/nonexistent"), &a).is_empty(),
        "fallback stub imports returned when source file is absent"
    );
}
