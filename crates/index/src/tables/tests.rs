use std::{env, fs};

use kiban_syntax::Parser;
use kiban_syntax::lang::Language;

use super::WorkspaceIndex;
use crate::IndexConfig;
use crate::entry::extract_file_entry;

fn index_rust(path: &str, src: &str) -> crate::FileIndexEntry {
    let mut parser = Parser::new();
    parser
        .set_language(&Language::Rust.grammar())
        .expect("rust grammar");
    let tree = parser.parse(src, None).expect("parse rust");
    extract_file_entry(
        path,
        Language::Rust,
        &tree,
        src.as_bytes(),
        &IndexConfig::default(),
    )
}

#[test]
fn live_upsert_rename_and_delete_match_fresh_build() {
    let mut index = WorkspaceIndex::new();
    let e1 = index_rust("src/a.rs", "pub struct Loader; impl Runner for Loader {}");
    let delta1 = index.upsert_entry(e1);
    assert!(delta1.stub_changed, "initial insert changes stub_hash");
    assert_eq!(index.files_for_symbol("Loader"), vec!["src/a.rs"]);
    assert_eq!(index.files_for_subtype("Runner"), vec!["src/a.rs"]);

    // Rename in place and drop the old symbol key.
    let e2 = index_rust("src/a.rs", "pub struct Engine; impl Runner for Engine {}");
    let delta2 = index.upsert_entry(e2);
    assert!(delta2.stub_changed, "rename changes stub_hash");
    assert!(
        index.files_for_symbol("Loader").is_empty(),
        "renamed symbol must drop old posting"
    );
    assert_eq!(index.files_for_symbol("Engine"), vec!["src/a.rs"]);

    assert!(
        index.remove_file("src/a.rs"),
        "removing existing file returns true"
    );
    assert_eq!(index.files_for_symbol("Engine"), Vec::<&str>::new());
    assert_eq!(index.files_for_subtype("Runner"), Vec::<&str>::new());
    assert!(
        !index.remove_file("src/missing.rs"),
        "removing unknown file returns false"
    );
    assert!(index.is_empty(), "empty index reports is_empty");
}

#[test]
fn persists_round_trip_and_handles_missing_or_corrupt_cache() {
    let mut index = WorkspaceIndex::new();
    let entry = index_rust(
        "src/mod.rs",
        "pub struct Widget; impl Display for Widget {}",
    );
    let _ = index.upsert_entry(entry);
    assert_eq!(index.len(), 1, "index has one file");
    assert!(
        index.get_by_path("src/mod.rs").is_some(),
        "get_by_path finds indexed entry"
    );
    assert_eq!(index.entries().count(), 1, "entries iterator yields 1");

    let cfg = IndexConfig::default();
    assert!(
        cfg.is_statement_container(Language::Rust, "block"),
        "default Rust statement container includes block"
    );
    assert_eq!(cfg.slab_config().min_ngram_len, 3);

    let cache_dir = env::temp_dir().join("kiban-index-test-cache");
    let cache_path = cache_dir.join("index.json");
    let _ = fs::remove_dir_all(&cache_dir);
    assert!(
        WorkspaceIndex::load_cache(&cache_path).is_empty(),
        "missing cache falls back to empty index"
    );
    assert!(
        !index
            .candidate_files_for_query("Widget", 1, &cfg)
            .is_empty(),
        "candidate_files_for_query must find indexed symbol"
    );
    index.save_cache(&cache_path).expect("save index");
    let loaded = WorkspaceIndex::load_cache(&cache_path);
    assert_eq!(loaded.files_for_symbol("Widget"), vec!["src/mod.rs"]);
    assert_eq!(loaded.files_for_subtype("Display"), vec!["src/mod.rs"]);
    assert!(
        WorkspaceIndex::load_cache(&cache_dir).is_empty(),
        "unreadable cache path falls back to empty index"
    );
    let _ = fs::remove_dir_all(&cache_dir);
}
