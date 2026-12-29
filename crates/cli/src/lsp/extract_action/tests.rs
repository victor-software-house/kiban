mod fixture;

use std::{collections::BTreeMap, slice};

use indoc::indoc;
use kiban_core::{
    diagnostic::{Diagnostic, RelatedLocation, Span},
    plan::{EditPlan, ExtractToFileConfig, FileEditPlan, Plan, Severity},
};
use kiban_duplicates::DUPLICATES_RULE;
use kiban_index::{IndexConfig, WorkspaceIndex, extract_file_entry};
use kiban_syntax::{
    Parser,
    lang::{Language, LanguageId},
};
use rstest::rstest;
use serde_json::json;

use self::fixture::ExtractFixture;
use super::{
    ExtractResolveInput, collect_scoped_extract_sources,
    duplicates::{duplicate_extract_actions, resolve_duplicate_extract_action},
    import_leaf_stem, is_blocked_by_boundaries, rust_parent_mod_candidates, same_lang_family,
};
use crate::lsp::{
    convert::path_to_uri,
    proto::{CODE_ACTION_KIND_REFACTOR_EXTRACT, ClientFileCreateSupport, Position, Range},
};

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

#[test]
fn duplicate_code_action_resolves_shared_helper_workspace_edit() {
    let fx = ExtractFixture::new("kiban-dup-extract-action");
    let src_a = indoc! {r#"
        export function checkBilling(raw: string) {
          const trimmed = raw.trim();
          if (trimmed.length === 0) {
            logError("billing");
          }
        }
    "#};
    let src_b = indoc! {r#"
        export function checkAuth(raw: string) {
          const cleaned = raw.trim();
          if (cleaned.length === 0) {
            logError("auth");
          }
        }
    "#};
    fx.write("src/billing.ts", src_a);
    fx.write("src/auth.ts", src_b);

    let start_a = src_a.find("const trimmed").expect("start a");
    let end_a = src_a.rfind('}').expect("end a");
    let start_b = src_b.find("const cleaned").expect("start b");
    let end_b = src_b.rfind('}').expect("end b");
    let diag = Diagnostic::builder()
        .rule_id(DUPLICATES_RULE)
        .path("src/billing.ts")
        .span(Span {
            line: 2,
            column: 3,
            end_line: 5,
            end_column: 4,
            byte_start: start_a,
            byte_end: end_a,
        })
        .severity(Severity::Warn)
        .message("duplicate code block")
        .related(vec![RelatedLocation {
            path: "src/auth.ts".to_owned(),
            span: Span {
                line: 2,
                column: 3,
                end_line: 5,
                end_column: 4,
                byte_start: start_b,
                byte_end: end_b,
            },
            message: "also duplicated here".to_owned(),
        }])
        .build();
    let uri_a = path_to_uri(fx.root(), "src/billing.ts");
    let req_range = Range {
        start: Position {
            line: 1,
            character: 0,
        },
        end: Position {
            line: 4,
            character: 5,
        },
    };
    let stubs =
        duplicate_extract_actions(fx.root(), &uri_a, src_a, slice::from_ref(&diag), req_range);
    assert_eq!(stubs.len(), 1);
    assert_eq!(
        stubs[0].action_category.as_deref(),
        Some(CODE_ACTION_KIND_REFACTOR_EXTRACT)
    );
    assert!(stubs[0].edit.is_none(), "stub stays lazy until resolve");

    let mut plan = Plan::default();
    plan.overrides.insert(
        DUPLICATES_RULE.to_owned(),
        json!({ "warn_tokens": 12, "warn_lines": 3 }),
    );
    let open = BTreeMap::from([("src/billing.ts".to_owned(), src_a.to_owned())]);
    let resolved = resolve_duplicate_extract_action(
        fx.root(),
        &plan,
        &open,
        "src/billing.ts",
        src_a,
        slice::from_ref(&diag),
        stubs[0].clone(),
    );
    let ws_edit = resolved.edit.expect("resolved workspace edit");
    let changes = ws_edit.changes.expect("in-place file changes");
    assert_eq!(changes.len(), 2, "updates both duplicate files");
}

#[test]
fn duplicate_code_action_re_detects_shifted_peer_and_rejects_drift() {
    let fx = ExtractFixture::new("kiban-dup-extract-action-shift");
    let src_a = indoc! {r#"
        export function checkBilling(raw: string) {
          const trimmed = raw.trim();
          if (trimmed.length === 0) {
            logError("billing");
          }
        }
    "#};
    let shifted_b = indoc! {r#"
        // comment 1
        // comment 2
        export function checkAuth(raw: string) {
          const cleaned = raw.trim();
          if (cleaned.length === 0) {
            logError("auth");
          }
        }
    "#};
    fx.write("src/billing.ts", src_a);
    fx.write("src/auth.ts", shifted_b);

    let stale_span = Span {
        line: 2,
        column: 3,
        end_line: 5,
        end_column: 4,
        byte_start: 0,
        byte_end: 10,
    };
    let diag = Diagnostic::builder()
        .rule_id(DUPLICATES_RULE)
        .path("src/billing.ts")
        .span(Span {
            byte_start: src_a.find("const trimmed").expect("start a"),
            byte_end: src_a.rfind('}').expect("end a"),
            ..stale_span
        })
        .severity(Severity::Warn)
        .message("duplicate code block")
        .related(vec![RelatedLocation {
            path: "src/auth.ts".to_owned(),
            span: stale_span,
            message: "stale peer span".to_owned(),
        }])
        .build();
    let uri_a = path_to_uri(fx.root(), "src/billing.ts");
    let req_range = Range {
        start: Position {
            line: 1,
            character: 0,
        },
        end: Position {
            line: 4,
            character: 5,
        },
    };
    let stubs =
        duplicate_extract_actions(fx.root(), &uri_a, src_a, slice::from_ref(&diag), req_range);
    let mut plan = Plan::default();
    plan.overrides.insert(
        DUPLICATES_RULE.to_owned(),
        json!({ "warn_tokens": 12, "warn_lines": 3 }),
    );
    let open = BTreeMap::from([("src/billing.ts".to_owned(), src_a.to_owned())]);
    let resolve = || {
        resolve_duplicate_extract_action(
            fx.root(),
            &plan,
            &open,
            "src/billing.ts",
            src_a,
            slice::from_ref(&diag),
            stubs[0].clone(),
        )
    };

    let shifted_changes = resolve()
        .edit
        .expect("re-detected clone resolves after peer comment shift")
        .changes
        .expect("shifted edits");
    let auth_edits = shifted_changes
        .get(&path_to_uri(fx.root(), "src/auth.ts"))
        .expect("auth edits");
    assert!(
        auth_edits.iter().all(|e| e.range.start.line >= 2),
        "shifted peer edits must target post-comment lines: {auth_edits:?}"
    );

    fx.write("src/auth.ts", "export const unrelated = 42;\n");
    assert!(resolve().edit.is_none(), "drifted peer must return None");
}
