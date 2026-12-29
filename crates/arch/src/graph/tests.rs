use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use indoc::indoc;
use kiban_index::{IndexConfig, extract_file_entry};
use kiban_syntax::{Parser, lang::Language};
use rstest::rstest;

use super::{
    ModuleGraph, ModuleRole, StubEdgeCache,
    imports::{extract_raw_imports, extract_raw_imports_from_source},
};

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
fn python_imports_and_init_reexports_build_module_graph_and_exports() {
    use super::exports::CanonicalExportIndex;

    let sources = BTreeMap::from([
        (
            "pkg/__init__.py".to_owned(),
            "from .billing import compute_tax\n".to_owned(),
        ),
        (
            "pkg/billing.py".to_owned(),
            indoc! {"
                import os
                from .common import clamp

                def compute_tax(amount: int) -> int:
                    return clamp(amount)
            "}
            .to_owned(),
        ),
        (
            "pkg/common.py".to_owned(),
            indoc! {"
                def clamp(value: int) -> int:
                    return max(0, value)
            "}
            .to_owned(),
        ),
        (
            "pkg/api/routes.py".to_owned(),
            indoc! {"
                from ..billing import compute_tax
                import pkg.common
            "}
            .to_owned(),
        ),
    ]);
    let entries: Vec<_> = sources
        .iter()
        .map(|(path, src)| index_entry(Language::Python, path, src))
        .collect();
    let mut cache = StubEdgeCache::default();
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut cache);
    let edges: BTreeSet<(&str, &str)> = graph
        .edges
        .iter()
        .map(|e| {
            (
                graph.nodes[e.from].path.as_str(),
                graph.nodes[e.to].path.as_str(),
            )
        })
        .collect();
    let expected = BTreeSet::from([
        ("pkg/__init__.py", "pkg/billing.py"),
        ("pkg/billing.py", "pkg/common.py"),
        ("pkg/billing.py", "ext:os"),
        ("pkg/api/routes.py", "pkg/billing.py"),
        ("pkg/api/routes.py", "pkg/common.py"),
    ]);
    assert!(
        expected.is_subset(&edges),
        "missing Python edges {expected:?} in {edges:?}"
    );

    let exports = CanonicalExportIndex::build_from_sources(&sources, &entries, &graph);
    let cands = exports.candidates_for_symbol("compute_tax");
    assert!(
        cands
            .iter()
            .any(|c| c.module_path == "pkg/__init__.py" && c.is_barrel),
        "expected __init__.py barrel export for compute_tax in {cands:?}"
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

#[rstest]
#[case::multiline_named_import(
    Language::TypeScript,
    "src/app.ts",
    indoc! {r#"
        import {
          handleCreate,
          handleExport,
        } from "./handlers";
    "#},
    ("./handlers", 1, false, false)
)]
#[case::multiline_tsx_import(
    Language::Tsx,
    "src/App.tsx",
    indoc! {r#"
        import {
          Button,
          Card,
        } from "./components";
        export const App = () => <Button />;
    "#},
    ("./components", 1, false, false)
)]
#[case::multiline_named_export(
    Language::TypeScript,
    "src/reexport.ts",
    indoc! {r#"
        export {
          alpha,
          beta,
        } from "./utils";
    "#},
    ("./utils", 1, false, false)
)]
#[case::barrel_star_export(
    Language::TypeScript,
    "src/index.ts",
    indoc! {r#"
        export * from "./barrel";
    "#},
    ("./barrel", 1, true, false)
)]
#[case::side_effect_import(
    Language::TypeScript,
    "src/boot.ts",
    indoc! {r#"
        import "./setup";
    "#},
    ("./setup", 1, false, false)
)]
#[case::static_require(
    Language::TypeScript,
    "src/cjs.ts",
    "const handlers = require('./handlers');\n",
    ("./handlers", 1, false, false)
)]
#[case::dynamic_require(
    Language::TypeScript,
    "src/cjs.ts",
    "const handlers = require(targetPath);\n",
    ("<dynamic-require>", 1, false, true)
)]
#[case::static_import_call(
    Language::TypeScript,
    "src/lazy.ts",
    "const mod = import('./lazy');\n",
    ("./lazy", 1, false, false)
)]
#[case::dynamic_import_call(
    Language::TypeScript,
    "src/lazy.ts",
    "const mod = import(modulePath);\n",
    ("<dynamic-import>", 1, false, true)
)]
#[case::commented_static_import_call(
    Language::TypeScript,
    "src/lazy.ts",
    r#"const mod = import(/* webpackChunkName: "chunk" */ './lazy');"#,
    ("./lazy", 1, false, false)
)]
#[case::commented_static_require_call(
    Language::TypeScript,
    "src/cjs.ts",
    "const mod = require(/* cjs */ './handlers');\n",
    ("./handlers", 1, false, false)
)]
fn extracts_multiline_and_dynamic_typescript_imports(
    #[case] lang: Language,
    #[case] path: &str,
    #[case] src: &str,
    #[case] expected: (&str, usize, bool, bool),
) {
    let entry = index_entry(lang, path, src);
    let raws = extract_raw_imports_from_source(src, &entry);
    let found = raws.iter().find(|r| r.specifier == expected.0).map(|r| {
        (
            r.specifier.as_str(),
            r.line,
            r.is_barrel_reexport,
            r.is_dynamic,
        )
    });
    assert_eq!(found, Some(expected), "extracted raw imports: {raws:?}");
}

#[test]
fn multiline_typescript_import_resolves_module_graph_edge() {
    let sources = BTreeMap::from([
        (
            "web/main.ts".to_owned(),
            indoc! {r#"
                import {
                  handleCreate,
                  handleExport,
                } from "./handlers";
            "#}
            .to_owned(),
        ),
        (
            "web/handlers.ts".to_owned(),
            indoc! {"
                export function handleCreate() {}
                export function handleExport() {}
            "}
            .to_owned(),
        ),
    ]);
    let entries = vec![
        index_entry(Language::TypeScript, "web/main.ts", &sources["web/main.ts"]),
        index_entry(
            Language::TypeScript,
            "web/handlers.ts",
            &sources["web/handlers.ts"],
        ),
    ];
    let mut cache = StubEdgeCache::default();
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut cache);
    let resolved: BTreeSet<(&str, &str)> = graph
        .edges
        .iter()
        .map(|edge| {
            (
                graph.nodes[edge.from].path.as_str(),
                graph.nodes[edge.to].path.as_str(),
            )
        })
        .collect();
    assert!(
        resolved.contains(&("web/main.ts", "web/handlers.ts")),
        "expected multiline TS import edge in {resolved:?}"
    );
}

#[test]
fn python_imports_resolve_submodules_relative_parents_and_dynamic() {
    let sources = BTreeMap::from([
        (
            "pkg/__init__.py".to_owned(),
            indoc! {"
                VERSION = '1.0'
                def helper_fn():
                    return 1
            "}
            .to_owned(),
        ),
        (
            "pkg/submod.py".to_owned(),
            indoc! {"
                from . import VERSION, sibling as sib
                from . import missing_attr
                def run():
                    return sib.work(VERSION)
            "}
            .to_owned(),
        ),
        (
            "pkg/sibling.py".to_owned(),
            indoc! {"
                def work(v):
                    return v
            "}
            .to_owned(),
        ),
        (
            "pkg/nested/deep.py".to_owned(),
            "from .. import *\n".to_owned(),
        ),
        (
            "app.py".to_owned(),
            indoc! {r#"
                import importlib
                import pkg.submod as sm
                from pkg import submod, helper_fn
                def load(name):
                    m1 = importlib.import_module("pkg.sibling")
                    m3 = __import__(name)
                    return (sm, submod, helper_fn, m1, m3)
            "#}
            .to_owned(),
        ),
        (
            "fstring.py".to_owned(),
            indoc! {r#"
                import importlib
                def load_plugin(name):
                    return importlib.import_module(f"plugins.{name}")
            "#}
            .to_owned(),
        ),
    ]);
    let entries: Vec<_> = sources
        .iter()
        .map(|(path, src)| index_entry(Language::Python, path, src))
        .collect();
    let mut cache = StubEdgeCache::default();
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut cache);
    let resolved: BTreeSet<(&str, &str)> = graph
        .edges
        .iter()
        .map(|edge| {
            (
                graph.nodes[edge.from].path.as_str(),
                graph.nodes[edge.to].path.as_str(),
            )
        })
        .collect();
    let expected = BTreeSet::from([
        ("app.py", "pkg/submod.py"),
        ("app.py", "pkg/__init__.py"),
        ("app.py", "pkg/sibling.py"),
        ("pkg/submod.py", "pkg/__init__.py"),
        ("pkg/submod.py", "pkg/sibling.py"),
        ("pkg/nested/deep.py", "pkg/__init__.py"),
    ]);
    assert!(
        expected.is_subset(&resolved),
        "missing expected edges; expected={expected:?} resolved={resolved:?}"
    );
    assert!(
        !resolved.iter().any(|(_, to)| to.starts_with("ext:.")),
        "relative Python imports must never produce bogus ext:. nodes: {resolved:?}"
    );
    let dynamic_files: BTreeSet<&str> = graph
        .evidence
        .unresolved_dynamic_imports
        .iter()
        .map(String::as_str)
        .collect();
    assert_eq!(
        dynamic_files,
        BTreeSet::from(["app.py", "fstring.py"]),
        "expected both f-string and variable dynamic imports in evidence"
    );
}

#[test]
fn external_package_names_truncate_dots_only_for_python() {
    let sources = BTreeMap::from([
        (
            "app.py".to_owned(),
            "from requests.auth import HTTPBasicAuth\n".to_owned(),
        ),
        (
            "web/client.ts".to_owned(),
            indoc! {r#"
                import io from "socket.io";
                import debounce from "lodash.debounce";
                export const used = [io, debounce];
            "#}
            .to_owned(),
        ),
    ]);
    let entries = vec![
        index_entry(Language::Python, "app.py", &sources["app.py"]),
        index_entry(
            Language::TypeScript,
            "web/client.ts",
            &sources["web/client.ts"],
        ),
    ];
    let mut cache = StubEdgeCache::default();
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut cache);
    let resolved: BTreeSet<(&str, &str)> = graph
        .edges
        .iter()
        .map(|edge| {
            (
                graph.nodes[edge.from].path.as_str(),
                graph.nodes[edge.to].path.as_str(),
            )
        })
        .collect();
    let expected = BTreeSet::from([
        ("app.py", "ext:requests"),
        ("web/client.ts", "ext:socket.io"),
        ("web/client.ts", "ext:lodash.debounce"),
    ]);
    assert!(
        expected.is_subset(&resolved),
        "expected={expected:?} resolved={resolved:?}"
    );
    let forbidden = BTreeSet::from([
        ("web/client.ts", "ext:socket"),
        ("web/client.ts", "ext:lodash"),
    ]);
    assert!(
        resolved.is_disjoint(&forbidden),
        "non-Python dotted npm packages must not be truncated: {resolved:?}"
    );
}

#[test]
fn python_init_absolute_self_import_drops_without_spurious_external_node() {
    let sources = BTreeMap::from([
        (
            "pkg/__init__.py".to_owned(),
            indoc! {"
                VERSION = '1.0'
                from pkg import VERSION
                from pkg import helper
            "}
            .to_owned(),
        ),
        (
            "pkg/helper.py".to_owned(),
            indoc! {"
                def run():
                    return 1
            "}
            .to_owned(),
        ),
        ("json.py".to_owned(), "import json\n".to_owned()),
    ]);
    let entries: Vec<_> = sources
        .iter()
        .map(|(path, src)| index_entry(Language::Python, path, src))
        .collect();
    let mut cache = StubEdgeCache::default();
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut cache);
    let resolved: BTreeSet<(&str, &str)> = graph
        .edges
        .iter()
        .map(|edge| {
            (
                graph.nodes[edge.from].path.as_str(),
                graph.nodes[edge.to].path.as_str(),
            )
        })
        .collect();
    let expected = BTreeSet::from([
        ("pkg/__init__.py", "pkg/helper.py"),
        ("json.py", "ext:json"),
    ]);
    assert!(
        expected.is_subset(&resolved),
        "expected={expected:?} resolved={resolved:?}"
    );
    let forbidden = BTreeSet::from([
        ("pkg/__init__.py", "ext:pkg"),
        ("pkg/__init__.py", "pkg/__init__.py"),
    ]);
    assert!(
        resolved.is_disjoint(&forbidden),
        "self-referencing __init__.py import must not create ext:pkg or self-edge: {resolved:?}"
    );
}
