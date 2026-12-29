mod fixture;

use std::{collections::BTreeMap, time::Duration};

use indoc::indoc;
use kiban_core::{
    diagnostic::{Diagnostic, Span},
    plan::{
        AuditLevel, DisableConfig, DynamicGrammarSpec, GrammarLibrarySpec, GrammarsConfig, Severity,
    },
};
use rstest::rstest;
use tree_sitter::LANGUAGE_VERSION;

use self::fixture::{GrammarSandbox, lib_filename};
use super::{
    DYNAMIC_GRAMMAR_ABI_RULE, DYNAMIC_GRAMMAR_HASH_RULE, DYNAMIC_GRAMMAR_LOAD_RULE,
    DYNAMIC_GRAMMAR_MISSING_RULE, DYNAMIC_GRAMMAR_UNTRUSTED_RULE, DynamicGrammarRegistry,
    DynamicLoadPolicy,
    sha256::{format_hex, sha256_bytes, sha256_file_hex},
    stage_verified_library, sweep_stale_stage_dirs_in,
};
use crate::{
    Parser,
    ignore::{apply_suppressions_with_config, collect_suppressions_with_syntax},
};

fn simple_spec(library: String, ext: &str, sha256: Option<String>) -> DynamicGrammarSpec {
    DynamicGrammarSpec {
        library: GrammarLibrarySpec::Path(library),
        symbol: None,
        extensions: vec![ext.to_owned()],
        filenames: Vec::new(),
        sha256,
        statement_containers: Vec::new(),
        comment_prefixes: Vec::new(),
        delimiters: Vec::new(),
        ignored_nodes: Vec::new(),
        skipped_nodes: Vec::new(),
    }
}

#[rstest]
#[case::empty(
    b"",
    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
)]
#[case::abc(
    b"abc",
    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
)]
#[case::two_blocks(
    b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
    "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
)]
fn sha256_matches_nist_vectors(#[case] input: &[u8], #[case] expected: &str) {
    assert_eq!(format_hex(&sha256_bytes(input)), expected);
}

#[test]
fn dynamic_registry_loads_valid_library_with_sha256_and_parses_inline_disables() {
    let sandbox = GrammarSandbox::new("valid");
    let lib_dir = sandbox.subdir("grammars");
    let lib_path = sandbox.compile_fixture(&lib_dir, "sql_grammar.c", "tree_sitter_sql", None);
    let digest = sha256_file_hex(&lib_path).expect("hash compiled library");

    let cfg = GrammarsConfig::default()
        .with_search_paths(vec!["grammars".to_owned()])
        .with_dynamic(BTreeMap::from([(
            "sql".to_owned(),
            DynamicGrammarSpec {
                library: GrammarLibrarySpec::Path(lib_filename("tree_sitter_sql")),
                symbol: None,
                extensions: vec!["sql".to_owned()],
                filenames: Vec::new(),
                sha256: Some(digest),
                statement_containers: vec!["program".to_owned()],
                comment_prefixes: vec!["--".to_owned()],
                delimiters: vec![",".to_owned(), ";".to_owned()],
                ignored_nodes: vec!["comment".to_owned()],
                skipped_nodes: Vec::new(),
            },
        )]))
        .with_on_missing(AuditLevel::Error)
        .with_on_abi_mismatch(AuditLevel::Error);

    let report = DynamicGrammarRegistry::load(sandbox.path(), &cfg, DynamicLoadPolicy::Allow);
    assert!(
        report.diagnostics.is_empty(),
        "valid dynamic grammar must load cleanly: {:?}",
        report.diagnostics
    );
    let sql = report.registry.get("sql").expect("sql grammar loaded");
    assert_eq!(sql.abi_version, LANGUAGE_VERSION);

    let mut parser = Parser::new();
    parser.set_language(&sql.language).expect("set language");
    let src = indoc! {"
        -- kiban-disable-next-line sql/no-star -- fixture
        SELECT * FROM users;
    "};
    let tree = parser.parse(src, None).expect("parse sql");
    assert!(!tree.root_node().has_error(), "parsed sql has no errors");

    let suppressions = collect_suppressions_with_syntax(
        "query.sql",
        &tree,
        src.as_bytes(),
        &DisableConfig::default(),
        sql.comment_syntax(),
    );
    assert_eq!(suppressions.entries.len(), 1, "parsed -- disable directive");
    assert_eq!(suppressions.entries[0].rule_ids, vec!["sql/no-star"]);
    let kept = apply_suppressions_with_config(
        "query.sql",
        &suppressions,
        vec![
            Diagnostic::builder()
                .rule_id("sql/no-star")
                .path("query.sql")
                .span(Span {
                    line: 2,
                    column: 8,
                    end_line: 2,
                    end_column: 9,
                    byte_start: 57,
                    byte_end: 58,
                })
                .severity(Severity::Error)
                .message("avoid SELECT *")
                .build(),
        ],
        &DisableConfig::default(),
    );
    assert!(kept.is_empty(), "inline disable must mute sql/no-star");
}

#[test]
fn dynamic_registry_rejects_bad_hash_missing_symbol_bad_abi_and_untrusted_loads() {
    let sandbox = GrammarSandbox::new("failures");
    let ctor_marker = sandbox.path().join("ctor-ran.txt");
    let valid_lib = sandbox.compile_fixture(
        sandbox.path(),
        "sql_grammar.c",
        "guarded_sql",
        Some(&ctor_marker),
    );
    let bad_abi_lib = sandbox.compile_fixture(sandbox.path(), "bad_abi.c", "bad_abi_sql", None);
    let missing_sym_lib =
        sandbox.compile_fixture(sandbox.path(), "missing_sym.c", "missing_sym_sql", None);

    let untrusted_cfg = GrammarsConfig::default().with_dynamic(BTreeMap::from([(
        "sql".to_owned(),
        simple_spec(valid_lib.display().to_string(), "sql", None),
    )]));
    let untrusted = DynamicGrammarRegistry::load(
        sandbox.path(),
        &untrusted_cfg,
        DynamicLoadPolicy::RequireTrust,
    );
    assert!(untrusted.registry.is_empty(), "untrusted loads nothing");
    assert_eq!(untrusted.diagnostics.len(), 1);
    assert_eq!(
        untrusted.diagnostics[0].rule_id,
        DYNAMIC_GRAMMAR_UNTRUSTED_RULE
    );
    assert!(
        !ctor_marker.exists(),
        "untrusted load must never execute library constructor"
    );

    let bad_hash_cfg = GrammarsConfig::default().with_dynamic(BTreeMap::from([(
        "sql".to_owned(),
        simple_spec(valid_lib.display().to_string(), "sql", Some("0".repeat(64))),
    )]));
    let bad_hash =
        DynamicGrammarRegistry::load(sandbox.path(), &bad_hash_cfg, DynamicLoadPolicy::Allow);
    assert!(bad_hash.registry.is_empty());
    assert_eq!(bad_hash.diagnostics[0].rule_id, DYNAMIC_GRAMMAR_HASH_RULE);
    assert_eq!(bad_hash.diagnostics[0].severity, Severity::Error);
    assert!(
        !ctor_marker.exists(),
        "hash mismatch must block before dlopen runs constructor"
    );

    let multi_cfg = GrammarsConfig::default()
        .with_dynamic(BTreeMap::from([
            (
                "badabi".to_owned(),
                simple_spec(bad_abi_lib.display().to_string(), "bad", None),
            ),
            (
                "nosym".to_owned(),
                simple_spec(missing_sym_lib.display().to_string(), "nosym", None),
            ),
            (
                "absent".to_owned(),
                simple_spec("does_not_exist.so".to_owned(), "abs", None),
            ),
        ]))
        .with_on_missing(AuditLevel::Warn)
        .with_on_abi_mismatch(AuditLevel::Error);

    let multi = DynamicGrammarRegistry::load(sandbox.path(), &multi_cfg, DynamicLoadPolicy::Allow);
    assert!(multi.registry.is_empty());
    assert_eq!(multi.diagnostics.len(), 3);
    assert!(
        multi
            .diagnostics
            .iter()
            .any(|d| d.rule_id == DYNAMIC_GRAMMAR_ABI_RULE && d.severity == Severity::Error),
        "bad ABI diagnostic expected: {:?}",
        multi.diagnostics
    );
    assert!(
        multi
            .diagnostics
            .iter()
            .any(|d| d.rule_id == DYNAMIC_GRAMMAR_LOAD_RULE && d.severity == Severity::Error),
        "missing symbol diagnostic expected: {:?}",
        multi.diagnostics
    );
    assert!(
        multi
            .diagnostics
            .iter()
            .any(|d| d.rule_id == DYNAMIC_GRAMMAR_MISSING_RULE && d.severity == Severity::Warn),
        "missing file warning expected: {:?}",
        multi.diagnostics
    );
}

#[test]
fn staged_library_uses_unique_private_dir_and_cleans_up_on_drop() {
    let sandbox = GrammarSandbox::new("stage-cleanup");
    let lib_path = sandbox.compile_fixture(sandbox.path(), "sql_grammar.c", "stage_sql", None);
    let digest = sha256_file_hex(&lib_path).expect("hash compiled library");

    let first = stage_verified_library("sql", &lib_path, &digest).expect("stage first copy");
    let second = stage_verified_library("sql", &lib_path, &digest).expect("stage second copy");
    assert_ne!(
        first.dir, second.dir,
        "each staged load must allocate a fresh unpredictable directory"
    );
    assert!(first.file.is_file());
    assert!(second.file.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let dir_mode = first
            .dir
            .metadata()
            .expect("stage dir meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700, "staging directory must be owner-only 0700");
    }

    let first_dir = first.dir.clone();
    let first_file = first.file.clone();
    first.finish_after_load();
    #[cfg(unix)]
    {
        assert!(
            !first_file.exists(),
            "staged file must unlink after load on unix"
        );
        assert!(
            !first_dir.exists(),
            "staged dir must be removed after load on unix"
        );
    }

    let second_dir = second.dir.clone();
    let second_file = second.file.clone();
    drop(second);
    assert!(!second_file.exists(), "staged file must clean up on drop");
    assert!(!second_dir.exists(), "staged dir must clean up on drop");
}

#[test]
fn sweep_stale_stage_dirs_removes_foreign_entries_and_respects_limit() {
    let sandbox = GrammarSandbox::new("stage-sweep");
    let own_dir = sandbox.subdir("kiban-grammars-42-0-0000000000000001");
    let foreign_a = sandbox.subdir("kiban-grammars-99-0-0000000000000002");
    let foreign_b = sandbox.subdir("kiban-grammars-100-0-0000000000000003");
    let unrelated = sandbox.subdir("keep-me-dir");

    let removed_first = sweep_stale_stage_dirs_in(sandbox.path(), 42, Duration::ZERO, 1);
    assert_eq!(removed_first, 1, "sweep must honor per-run removal cap");
    assert!(own_dir.exists(), "own pid staging dir must be preserved");
    assert!(unrelated.exists(), "unrelated temp dir must be preserved");

    let removed_rest = sweep_stale_stage_dirs_in(sandbox.path(), 42, Duration::ZERO, 8);
    assert_eq!(
        removed_rest, 1,
        "second sweep removes remaining foreign dir"
    );
    assert!(!foreign_a.exists() && !foreign_b.exists());
    assert!(own_dir.exists());
    assert!(unrelated.exists());
}
