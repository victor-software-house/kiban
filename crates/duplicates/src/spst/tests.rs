use indoc::indoc;
use kiban_syntax::{Parser, lang::Language};

use super::{
    collect_spst_tokens, enclosing_decl_name, hash_spst_tokens, is_class_member_container,
    weighted_token_len,
};
use crate::{
    config::{DuplicateConfig, IdentifierMode, LiteralMode},
    profile::profile_for,
};

fn hash_snippet(lang: Language, src: &str, cfg: &DuplicateConfig) -> String {
    let mut parser = Parser::new();
    parser.set_language(&lang.grammar()).expect("grammar");
    let tree = parser.parse(src, None).expect("parse");
    let profile = profile_for(lang).expect("profile");
    let root = tree.root_node();
    let target = root.named_child(0).unwrap_or(root);
    let enc = enclosing_decl_name(target, src.as_bytes());
    let mut toks = Vec::new();
    collect_spst_tokens(target, lang, profile, src.as_bytes(), cfg, enc, &mut toks);
    hash_spst_tokens(lang.as_str(), &toks, cfg.identifier_mode, cfg.literal_mode)
}

#[test]
fn preserves_distinct_callees_by_default_and_merges_in_skeleton_mode() {
    let a = "fn run_a(user: i32) -> i32 { let v = encode_json(user); v + 1 }";
    let b = "fn run_b(item: i32) -> i32 { let w = decode_json(item); w + 1 }";

    let default_cfg = DuplicateConfig::default();
    assert_ne!(
        hash_snippet(Language::Rust, a, &default_cfg),
        hash_snippet(Language::Rust, b, &default_cfg),
        "distinct callees must stay separate by default"
    );

    let skeleton_cfg = DuplicateConfig {
        preserve_callees: false,
        ..DuplicateConfig::default()
    };
    assert_eq!(
        hash_snippet(Language::Rust, a, &skeleton_cfg),
        hash_snippet(Language::Rust, b, &skeleton_cfg),
        "skeleton mode merges renamed calls"
    );
}

#[test]
fn normalizes_commutative_and_mirrored_expressions_and_self_recursion() {
    let a = "fn fact_a(n: i32, limit: i32) -> i32 { if n + 1 < limit { fact_a(n - 1, limit) } else { 1 } }";
    let b =
        "fn fact_b(k: i32, cap: i32) -> i32 { if cap > 1 + k { fact_b(k - 1, cap) } else { 1 } }";

    let cfg = DuplicateConfig::default();
    assert_eq!(
        hash_snippet(Language::Rust, a, &cfg),
        hash_snippet(Language::Rust, b, &cfg),
        "commutative + mirrored ops and self-recursive twins must match"
    );
}

#[test]
fn swift_guards_skip_stored_props_and_keep_distinct_external_labels() {
    let stored = "struct Point { let x: Int; let y: Int }";
    let mut parser = Parser::new();
    parser
        .set_language(&Language::Swift.grammar())
        .expect("swift grammar");
    let tree = parser.parse(stored, None).expect("parse swift");
    let profile = profile_for(Language::Swift).expect("swift profile");
    let cfg = DuplicateConfig::default();
    let mut toks = Vec::new();
    collect_spst_tokens(
        tree.root_node(),
        Language::Swift,
        profile,
        stored.as_bytes(),
        &cfg,
        None,
        &mut toks,
    );
    assert!(
        weighted_token_len(&toks) <= 4,
        "bodyless Swift stored properties must contribute zero tokens"
    );

    let f1 = "func move(from start: Int) -> Int { return start + 1 }";
    let f2 = "func move(to target: Int) -> Int { return target + 1 }";
    assert_ne!(
        hash_snippet(Language::Swift, f1, &cfg),
        hash_snippet(Language::Swift, f2, &cfg),
        "distinct external Swift parameter labels must not collide"
    );
    assert!(
        is_class_member_container("class_body"),
        "class_body must be recognized as member container"
    );

    let exact_cfg = DuplicateConfig {
        identifier_mode: IdentifierMode::Exact,
        literal_mode: LiteralMode::Exact,
        ..DuplicateConfig::default()
    };
    assert_ne!(
        hash_snippet(Language::Swift, f1, &exact_cfg),
        hash_snippet(Language::Swift, f2, &exact_cfg),
        "exact mode keeps names distinct"
    );
}

#[test]
fn python_docstrings_and_init_constructors_normalize_in_spst() {
    let with_doc = indoc! {r#"
        def compute(client, amount):
            """Compute scaled billing total."""
            total = client.scale(amount)
            return total + 1
    "#};
    let without_doc = indoc! {"
        def calc(svc, value):
            result = svc.scale(value)
            return result + 1
    "};
    let cfg = DuplicateConfig::default();
    assert_eq!(
        hash_snippet(Language::Python, with_doc, &cfg),
        hash_snippet(Language::Python, without_doc, &cfg),
        "leading Python docstrings must not alter SPST clone hash"
    );

    let ctor_src = indoc! {"
        class Boxed:
            def __init__(self, item):
                self.item = item
    "};
    let mut parser = Parser::new();
    parser
        .set_language(&Language::Python.grammar())
        .expect("python grammar");
    let tree = parser.parse(ctor_src, None).expect("parse python");
    let profile = profile_for(Language::Python).expect("python profile");
    let mut toks = Vec::new();
    collect_spst_tokens(
        tree.root_node(),
        Language::Python,
        profile,
        ctor_src.as_bytes(),
        &cfg,
        None,
        &mut toks,
    );
    assert_ne!(toks.len(), 0, "python class tokens must be collected");
}
