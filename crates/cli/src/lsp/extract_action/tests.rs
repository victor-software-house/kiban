mod fixture;

use std::collections::BTreeMap;

use indoc::indoc;
use kiban_core::plan::{EditPlan, ExtractToFileConfig, FileEditPlan, Plan};
use kiban_index::{IndexConfig, WorkspaceIndex, extract_file_entry};
use kiban_syntax::{
    Parser,
    lang::{Language, LanguageId},
};
use rstest::rstest;
use serde_json::json;

use self::fixture::ExtractFixture;
use super::{
    ExtractResolveInput, collect_scoped_extract_sources, import_leaf_stem,
    is_blocked_by_boundaries, rust_parent_mod_candidates, same_lang_family,
};
use crate::lsp::proto::ClientFileCreateSupport;

#[rstest]
#[case::root_file("src/alpha.rs", &["src/lib.rs", "src/main.rs"])]
#[case::nested_crate("crates/cli/src/sub/alpha.rs", &["crates/cli/src/sub.rs", "crates/cli/src/sub/mod.rs"])]
#[case::mod_file("src/sub/mod.rs", &["src/lib.rs", "src/main.rs"])]
#[case::lib_rs("src/lib.rs", &[])]
#[case::main_rs("src/main.rs", &[])]
fn rust_parent_mod_candidates_resolves_expected_parents(
    #[case] target: &str,
    #[case] expected: &[&str],
) {
    assert_eq!(rust_parent_mod_candidates(target), expected);
}

#[rstest]
#[case::same_rust(Some(Language::Rust), LanguageId::Builtin(Language::Rust), true)]
#[case::ts_to_tsx(Some(Language::TypeScript), LanguageId::Builtin(Language::Tsx), true)]
#[case::tsx_to_ts(Some(Language::Tsx), LanguageId::Builtin(Language::TypeScript), true)]
#[case::rust_to_ts(Some(Language::Rust), LanguageId::Builtin(Language::TypeScript), false)]
#[case::none_source(None, LanguageId::Builtin(Language::Rust), false)]
#[case::dynamic_cand(Some(Language::Rust), LanguageId::from_key_or_dynamic("sql"), false)]
fn same_lang_family_matches_expected_pairs(
    #[case] source: Option<Language>,
    #[case] candidate: LanguageId,
    #[case] expected: bool,
) {
    assert_eq!(same_lang_family(source, &candidate), expected);
}

#[rstest]
#[case::ts_rel(r#""./helper""#, Some("helper"))]
#[case::rust_path("crate::foo::bar;", Some("bar"))]
#[case::empty("   ", None)]
fn import_leaf_stem_extracts_tail_stem(#[case] spec: &str, #[case] expected: Option<&str>) {
    assert_eq!(import_leaf_stem(spec).as_deref(), expected);
}

fn seed_ts_workspace(fx: &ExtractFixture) -> (WorkspaceIndex, String) {
    let files = [
        (
            "src/cli/entry.ts",
            indoc! {r#"
                import { helper } from "./helper";
                export function run(): string { return helper(); }
            "#},
        ),
        (
            "src/cli/helper.ts",
            indoc! {r#"
                export function helper(): string { return "hi"; }
            "#},
        ),
        (
            "src/cli/caller.ts",
            indoc! {r#"
                import { run } from "./entry";
                export const out = run();
            "#},
        ),
        ("src/other/unrelated.ts", "export const unused = 1;\n"),
    ];

    let mut parser = Parser::new();
    parser
        .set_language(&Language::TypeScript.try_grammar().expect("ts"))
        .expect("set ts");
    let mut index = WorkspaceIndex::new();
    for (rel, body) in files {
        fx.write(rel, body);
        let tree = parser.parse(body.as_bytes(), None).expect("parse");
        let entry = extract_file_entry(
            rel,
            Language::TypeScript,
            &tree,
            body.as_bytes(),
            &IndexConfig::default(),
        );
        index.upsert_entry(entry);
    }
    (index, files[0].1.to_owned())
}

#[test]
fn scoped_extract_sources_and_boundary_check_use_workspace_index() {
    let fx = ExtractFixture::new("kiban-extract-action-unit");
    let (index, entry_src) = seed_ts_workspace(&fx);

    let mut plan = Plan::default();
    plan.overrides.insert(
        "architecture".to_owned(),
        json!({
            "layers": [{
                "name": "app-layers",
                "layers": ["src/cli", "src/core"],
                "severity": "error"
            }]
        }),
    );

    let open_buffers = BTreeMap::from([("src/cli/entry.ts".to_owned(), entry_src.clone())]);
    let input = ExtractResolveInput {
        repo_root: fx.root(),
        plan: &plan,
        workspace_index: &index,
        open_buffers: &open_buffers,
        rel_path: "src/cli/entry.ts",
        target_path: "src/core/moved.ts",
        source: &entry_src,
        expected_content_hash: "",
        file_create_support: ClientFileCreateSupport::Supported,
    };

    let cfg = ExtractToFileConfig::default();
    let symbols = vec!["run".to_owned()];
    let mut scoped = collect_scoped_extract_sources(&input, &symbols, &cfg);
    assert!(scoped.contains_key("src/cli/entry.ts"));
    assert!(scoped.contains_key("src/cli/caller.ts"));
    assert!(
        !scoped.contains_key("src/other/unrelated.ts"),
        "unrelated files must not be loaded from disk"
    );

    let edit_plan = EditPlan {
        id: "refactor/extract-to-file".to_owned(),
        summary: "move run into core".to_owned(),
        confidence: 1.0,
        files: vec![FileEditPlan::new_file(
            "src/core/moved.ts".into(),
            indoc! {r#"
                import { helper } from "../cli/helper";
                export function run(): string { return helper(); }
            "#}
            .to_owned(),
        )],
        evidence: None,
    };
    assert!(
        is_blocked_by_boundaries(&input, &cfg, &mut scoped, &edit_plan),
        "moving cli->helper call into core must be blocked by app-layers"
    );
    assert!(
        scoped.contains_key("src/cli/helper.ts"),
        "direct import neighbor must be loaded for boundary check"
    );

    let empty_plan = Plan::default();
    let no_arch_input = ExtractResolveInput {
        plan: &empty_plan,
        ..input
    };
    assert!(!is_blocked_by_boundaries(
        &no_arch_input,
        &cfg,
        &mut scoped,
        &edit_plan
    ));
}
