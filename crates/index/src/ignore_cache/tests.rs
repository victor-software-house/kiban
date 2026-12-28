use rstest::rstest;

use super::{
    IgnoreFrameCache, IgnoreFrameKey, ROOT_PARENT_HASH, folder_depth, is_same_or_descendant,
    normalize_folder_path, parent_folder,
};

fn hash_str(text: &str) -> [u8; 32] {
    *blake3::hash(text.as_bytes()).as_bytes()
}

#[rstest]
#[case::empty("", "")]
#[case::dot(".", "")]
#[case::dot_slash("./", "")]
#[case::leading_dot_slash("./crates/a/", "crates/a")]
#[case::windows_sep(r"crates\a\sub\", "crates/a/sub")]
fn normalize_folder_path_cases(#[case] raw: &str, #[case] expected: &str) {
    assert_eq!(normalize_folder_path(raw), expected);
}

#[rstest]
#[case::root("", 0)]
#[case::top("crates", 1)]
#[case::nested("crates/a/sub", 3)]
fn folder_depth_cases(#[case] folder: &str, #[case] expected: usize) {
    assert_eq!(folder_depth(folder), expected);
}

#[rstest]
#[case::root_matches_all("crates/a", "", true)]
#[case::same("crates/a", "crates/a", true)]
#[case::child("crates/a/sub", "crates/a", true)]
#[case::sibling("crates/b", "crates/a", false)]
#[case::prefix_collision("crates/alpha", "crates/a", false)]
fn descendant_boundary_checks(
    #[case] candidate: &str,
    #[case] ancestor: &str,
    #[case] expected: bool,
) {
    assert_eq!(is_same_or_descendant(candidate, ancestor), expected);
}

#[rstest]
#[case::root("", None)]
#[case::top("crates", Some(""))]
#[case::nested("crates/a/sub", Some("crates/a"))]
fn parent_folder_cases(#[case] folder: &str, #[case] expected: Option<&str>) {
    assert_eq!(parent_folder(folder), expected);
}

#[test]
fn cache_keys_on_folder_content_and_parent_and_resets_subtree_only() {
    let mut cache: IgnoreFrameCache<&'static str> = IgnoreFrameCache::new();
    let root_key = IgnoreFrameKey::new("", hash_str("root-v1"), ROOT_PARENT_HASH);
    let root_chain = cache.insert(root_key.clone(), "root");

    let a_key = IgnoreFrameKey::new("crates/a", hash_str("a-v1"), root_chain);
    let a_chain = cache.insert(a_key.clone(), "a");

    let a_sub_key = IgnoreFrameKey::new("crates/a/sub", hash_str("sub-v1"), a_chain);
    let _a_sub_chain = cache.insert(a_sub_key.clone(), "a-sub");

    let b_key = IgnoreFrameKey::new("crates/b", hash_str("b-v1"), root_chain);
    let _b_chain = cache.insert(b_key.clone(), "b");

    let alpha_key = IgnoreFrameKey::new("crates/alpha", hash_str("alpha-v1"), root_chain);
    let _alpha_chain = cache.insert(alpha_key.clone(), "alpha");

    assert_eq!(cache.len(), 5);
    assert_eq!(cache.get(&a_sub_key).map(|e| e.frame), Some("a-sub"));

    // A new parent hash misses the cache even with the same file hash.
    let stale_parent_key = IgnoreFrameKey::new("crates/a/sub", hash_str("sub-v1"), hash_str("old"));
    assert!(
        cache.get(&stale_parent_key).is_none(),
        "parent hash mismatch must miss cache"
    );

    // Dropping crates/a clears crates/a and crates/a/sub, not root, crates/b,
    // or crates/alpha.
    let evicted = cache.invalidate_subtree("crates/a");
    assert_eq!(evicted, 2, "must evict only crates/a and crates/a/sub");
    assert!(cache.get(&a_key).is_none(), "crates/a evicted");
    assert!(cache.get(&a_sub_key).is_none(), "crates/a/sub evicted");
    assert_eq!(
        cache.get(&root_key).map(|e| e.frame),
        Some("root"),
        "root stays cached"
    );
    assert_eq!(
        cache.get(&b_key).map(|e| e.frame),
        Some("b"),
        "sibling crates/b stays cached"
    );
    assert_eq!(
        cache.get(&alpha_key).map(|e| e.frame),
        Some("alpha"),
        "prefix-similar crates/alpha stays cached"
    );

    // Dropping root clears all cached frames.
    let cleared = cache.invalidate_subtree("");
    assert_eq!(cleared, 3);
    assert!(cache.is_empty());
}
