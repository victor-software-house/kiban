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
}
