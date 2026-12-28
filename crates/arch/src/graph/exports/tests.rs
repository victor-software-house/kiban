use std::collections::BTreeMap;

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
