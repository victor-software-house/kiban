use std::collections::BTreeMap;

use indoc::indoc;
use kiban_index::{IndexConfig, extract_file_entry};
use kiban_syntax::{Parser, lang::Language};

use super::CanonicalExportIndex;
use crate::graph::{ModuleGraph, StubEdgeCache};

#[test]
fn namespace_reexport_emits_single_alias_instead_of_wildcard() {
    let mut sources = BTreeMap::new();
    let mut entries = Vec::new();
    let mut parser = Parser::new();
    parser
        .set_language(&Language::TypeScript.try_grammar().expect("ts"))
        .expect("set ts");
    for (path, body) in [
        ("src/leaf.ts", "export function helper() { return 1; }\n"),
        ("src/ns.ts", "export * as leafNs from \"./leaf\";\n"),
        ("src/wild.ts", "export * from \"./leaf\";\n"),
    ] {
        sources.insert(path.to_owned(), body.to_owned());
        let tree = parser.parse(body.as_bytes(), None).expect("parse");
        entries.push(extract_file_entry(
            path,
            Language::TypeScript,
            &tree,
            body.as_bytes(),
            &IndexConfig::default(),
        ));
    }
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut StubEdgeCache::default());
    let index = CanonicalExportIndex::build_from_sources(&sources, &entries, &graph);
    let paths = |sym| -> Vec<&str> {
        index
            .candidates_for_symbol(sym)
            .iter()
            .map(|c| c.module_path.as_str())
            .collect()
    };
    assert_eq!(paths("helper"), vec!["src/leaf.ts", "src/wild.ts"]);
    assert_eq!(paths("leafNs"), vec!["src/ns.ts"]);
}

#[test]
fn python_init_reexports_handle_multiline_parentheses_aliases_comments_and_wildcards() {
    let mut sources = BTreeMap::new();
    let mut entries = Vec::new();
    let mut parser = Parser::new();
    parser
        .set_language(&Language::Python.try_grammar().expect("py"))
        .expect("set py");
    for (path, body) in [
        (
            "pkg/billing.py",
            indoc! {"
                def compute_tax(amount):
                    return amount

                def refund_tax(amount):
                    return amount
            "},
        ),
        (
            "pkg/extras.py",
            indoc! {"
                def extra_fn():
                    return 1
            "},
        ),
        (
            "pkg/__init__.py",
            indoc! {"
                from .billing import (
                    compute_tax,  # noqa: F401
                    refund_tax as refund,  # noqa: F401
                )
                from .extras import *  # noqa: F403
            "},
        ),
    ] {
        sources.insert(path.to_owned(), body.to_owned());
        let tree = parser.parse(body.as_bytes(), None).expect("parse");
        entries.push(extract_file_entry(
            path,
            Language::Python,
            &tree,
            body.as_bytes(),
            &IndexConfig::default(),
        ));
    }
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut StubEdgeCache::default());
    let index = CanonicalExportIndex::build_from_sources(&sources, &entries, &graph);
    let paths = |sym| -> Vec<&str> {
        index
            .candidates_for_symbol(sym)
            .iter()
            .map(|c| c.module_path.as_str())
            .collect()
    };
    assert_eq!(
        paths("compute_tax"),
        vec!["pkg/__init__.py", "pkg/billing.py"]
    );
    assert_eq!(paths("refund"), vec!["pkg/__init__.py"]);
    assert_eq!(paths("extra_fn"), vec!["pkg/__init__.py", "pkg/extras.py"]);
}

#[test]
fn ts_reexport_ignores_double_quotes_in_trailing_comment() {
    let mut sources = BTreeMap::new();
    let mut entries = Vec::new();
    let mut parser = Parser::new();
    parser
        .set_language(&Language::TypeScript.try_grammar().expect("ts"))
        .expect("set ts");
    for (path, body) in [
        ("src/leaf.ts", "export function helper() { return 1; }\n"),
        (
            "src/barrel.ts",
            indoc! {r#"
                export { helper } from './leaf'; // keep "legacy" name
            "#},
        ),
    ] {
        sources.insert(path.to_owned(), body.to_owned());
        let tree = parser.parse(body.as_bytes(), None).expect("parse");
        entries.push(extract_file_entry(
            path,
            Language::TypeScript,
            &tree,
            body.as_bytes(),
            &IndexConfig::default(),
        ));
    }
    let graph = ModuleGraph::build_from_sources(&sources, &entries, &mut StubEdgeCache::default());
    let index = CanonicalExportIndex::build_from_sources(&sources, &entries, &graph);
    let paths: Vec<&str> = index
        .candidates_for_symbol("helper")
        .iter()
        .map(|c| c.module_path.as_str())
        .collect();
    assert_eq!(paths, vec!["src/barrel.ts", "src/leaf.ts"]);
}
