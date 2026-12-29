use std::path::PathBuf;

use kiban_core::plan::GrammarsConfig;
use kiban_syntax::{dynamic::LoadedDynamicGrammar, lang::Language};
use rstest::rstest;
use serde_json::json;

use super::{ProfileView, profile_for};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SkipExpectation {
    Skipped,
    Kept,
}

fn fake_dynamic_grammar(extra_skipped: &[&str]) -> LoadedDynamicGrammar {
    let cfg = GrammarsConfig::from_json_override(&json!({
        "dynamic": {
            "python": {
                "library": "libpython.so",
                "extensions": ["py"],
                "skip_node_kinds": extra_skipped,
            }
        }
    }))
    .expect("valid dynamic grammar config");
    let spec = cfg
        .dynamic
        .get("python")
        .expect("python spec present")
        .clone();
    LoadedDynamicGrammar {
        id: "python".to_owned(),
        library_path: PathBuf::from("libpython.so"),
        symbol: "tree_sitter_python".to_owned(),
        spec,
        abi_version: 14,
        language: Language::Rust.grammar(),
    }
}

#[rstest]
#[case::python_import("import_statement", SkipExpectation::Skipped)]
#[case::python_import_from("import_from_statement", SkipExpectation::Skipped)]
#[case::python_future_import("future_import_statement", SkipExpectation::Skipped)]
#[case::go_or_swift_import("import_declaration", SkipExpectation::Skipped)]
#[case::go_package("package_clause", SkipExpectation::Skipped)]
#[case::rust_use("use_declaration", SkipExpectation::Skipped)]
#[case::custom_skip("decorator", SkipExpectation::Skipped)]
#[case::regular_stmt("return_statement", SkipExpectation::Kept)]
fn dynamic_profile_skips_generic_and_configured_subtrees(
    #[case] node_name: &str,
    #[case] expected: SkipExpectation,
) {
    let grammar = fake_dynamic_grammar(&["decorator"]);
    let view = ProfileView::for_dynamic(&grammar);
    let actual = if view.is_skipped_subtree(node_name) {
        SkipExpectation::Skipped
    } else {
        SkipExpectation::Kept
    };
    assert_eq!(actual, expected, "dynamic skip mismatch for {node_name}");
}

#[test]
fn rust_profile_includes_let_declaration_candidate() {
    let profile = profile_for(Language::Rust).expect("rust profile");
    assert!(
        profile.is_candidate_subtree("let_declaration"),
        "long Rust let_declaration iterator chains must be candidate subtrees"
    );

    let py = profile_for(Language::Python).expect("python profile");
    assert!(py.is_skipped_subtree("import_from_statement"));
    assert!(py.is_candidate_subtree("function_definition"));
    assert!(py.is_statement_container("block"));
}
