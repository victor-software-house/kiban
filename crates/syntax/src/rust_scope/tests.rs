use rstest::rstest;

use super::{is_cfg_test_attribute, is_cfg_test_only_attribute, split_top_level_args};

#[rstest]
#[case::plain_test("#[cfg(test)]", "both")]
#[case::inner_test("#![cfg(test)]", "both")]
#[case::doctest("#[cfg(doctest)]", "or_doctest")]
#[case::all_with_test("#[cfg(all(unix, test))]", "both")]
#[case::all_with_doctest("#[cfg(all(unix, doctest))]", "or_doctest")]
#[case::any_test_or_doctest("#[cfg(any(test, doctest))]", "or_doctest")]
#[case::any_test_only("#[cfg(any(test, all(unix, test)))]", "both")]
#[case::any_with_non_test("#[cfg(any(test, unix))]", "none")]
#[case::not_cfg("#[allow(dead_code)]", "none")]
#[case::unix_only("#[cfg(unix)]", "none")]
fn cfg_test_attribute_classification(#[case] attr: &str, #[case] expected: &str) {
    let or_doctest = is_cfg_test_attribute(attr);
    let test_only = is_cfg_test_only_attribute(attr);
    let actual = match (or_doctest, test_only) {
        (true, true) => "both",
        (true, false) => "or_doctest",
        (false, false) => "none",
        (false, true) => "invalid",
    };
    assert_eq!(actual, expected, "cfg classification for {attr}");
}

#[test]
fn split_top_level_args_respects_nested_groups_and_escaped_strings() {
    let parts = split_top_level_args(
        r#"all(unix, feature = "a, \"b\""), any([1, 2], {3, 4}), target_os = "linux""#,
    );
    assert_eq!(
        parts,
        vec![
            r#"all(unix, feature = "a, \"b\"")"#,
            "any([1, 2], {3, 4})",
            r#"target_os = "linux""#,
        ],
        "top-level comma split ignores commas inside strings and delimiters"
    );
}

#[cfg(feature = "rust")]
mod rust_ast {
    use indoc::indoc;
    use rstest::rstest;
    use tree_sitter::Node;

    use crate::{
        Parser, Tree,
        lang::Language,
        rust_scope::{
            has_test_fn_attribute, is_in_rust_test_code, is_inside_dedent_macro,
            is_insta_inline_snapshot,
        },
    };

    fn parse_rust(src: &str) -> Tree {
        let mut parser = Parser::new();
        let grammar = Language::Rust.try_grammar().expect("rust grammar enabled");
        parser.set_language(&grammar).expect("set rust language");
        parser.parse(src, None).expect("parse rust source")
    }

    fn find_first<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
        if node.kind() == kind {
            return Some(node);
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if let Some(found) = find_first(child, kind) {
                return Some(found);
            }
        }
        None
    }

    fn find_nth<'a>(node: Node<'a>, kind: &str, target_index: usize) -> Option<Node<'a>> {
        fn walk<'a>(
            node: Node<'a>,
            kind: &str,
            seen: &mut usize,
            target_index: usize,
        ) -> Option<Node<'a>> {
            if node.kind() == kind {
                if *seen == target_index {
                    return Some(node);
                }
                *seen += 1;
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if let Some(found) = walk(child, kind, seen, target_index) {
                    return Some(found);
                }
            }
            None
        }
        let mut seen = 0usize;
        walk(node, kind, &mut seen, target_index)
    }

    #[rstest]
    #[case::direct_indoc(r#"fn f() { let s = indoc! { "hello" }; }"#, "dedent")]
    #[case::nested_indoc(r#"fn f() { assert_eq!(x, indoc! { "hello" }); }"#, "dedent")]
    #[case::ctl_doc_code_block(r#"fn f() { doc! { code_block { "hello" } }; }"#, "dedent")]
    #[case::ctl_doc_code_block_lang(
        r#"fn f() { doc! { code_block(rust) { "hello" } }; }"#,
        "dedent"
    )]
    #[case::ctl_doc_code_block_nested(
        r#"fn f() { outer!(doc! { code_block { "hello" } }); }"#,
        "dedent"
    )]
    #[case::ctl_doc_verbatim_not_dedent(
        r#"fn f() { doc! { code_block(verbatim) { "hello" } }; }"#,
        "plain"
    )]
    #[case::regular_string(r#"fn f() { let s = "hello"; }"#, "plain")]
    fn dedent_macro_detection(#[case] src: &str, #[case] expected: &str) {
        let tree = parse_rust(src);
        let lit = find_first(tree.root_node(), "string_literal").expect("string literal");
        let actual = if is_inside_dedent_macro(lit, src.as_bytes()) { "dedent" } else { "plain" };
        assert_eq!(actual, expected, "dedent classification for {src}");
    }

    #[test]
    fn insta_inline_snapshot_detects_at_prefixed_literal() {
        let snap_src = r#"fn f() { insta::assert_snapshot!(x, @"hello"); }"#;
        let snap_tree = parse_rust(snap_src);
        let snap_lit = find_first(snap_tree.root_node(), "string_literal").expect("snap literal");
        assert!(
            is_insta_inline_snapshot(snap_lit, snap_src.as_bytes()),
            "insta @-prefixed literal must be recognized"
        );

        let plain_src = r#"fn f() { insta::assert_snapshot!(x, "hello"); }"#;
        let plain_tree = parse_rust(plain_src);
        let plain_lit =
            find_first(plain_tree.root_node(), "string_literal").expect("plain literal");
        assert!(
            !is_insta_inline_snapshot(plain_lit, plain_src.as_bytes()),
            "literal without @ prefix is not an inline snapshot"
        );
    }

    #[test]
    fn rust_test_code_and_fn_attribute_detection() {
        let inner_attr_src = indoc! {"
            #![cfg(test)]
            fn helper() {}
        "};
        let inner_tree = parse_rust(inner_attr_src);
        let helper_fn = find_first(inner_tree.root_node(), "function_item").expect("helper fn");
        assert!(
            is_in_rust_test_code("src/lib.rs", helper_fn, inner_attr_src.as_bytes()),
            "file-level #![cfg(test)] marks items as test code"
        );

        let adj_before = indoc! {"
            #[cfg(test)]
            // comment
            #[inline]
            fn helper() {}
        "};
        let adj_before_tree = parse_rust(adj_before);
        let second_attr =
            find_nth(adj_before_tree.root_node(), "attribute_item", 1).expect("second attr");
        assert!(
            is_in_rust_test_code("src/lib.rs", second_attr, adj_before.as_bytes()),
            "attribute following #[cfg(test)] counts as test code"
        );

        let adj_after = indoc! {"
            #[inline]
            // comment
            #[cfg(test)]
            fn helper() {}
        "};
        let adj_after_tree = parse_rust(adj_after);
        let first_attr =
            find_nth(adj_after_tree.root_node(), "attribute_item", 0).expect("first attr");
        assert!(
            is_in_rust_test_code("src/lib.rs", first_attr, adj_after.as_bytes()),
            "attribute preceding #[cfg(test)] counts as test code"
        );

        let rstest_src = indoc! {"
            #[rstest]
            // doc
            fn sample() {}
            struct NotFn;
        "};
        let rstest_tree = parse_rust(rstest_src);
        let sample_fn = find_first(rstest_tree.root_node(), "function_item").expect("sample fn");
        let not_fn = find_first(rstest_tree.root_node(), "struct_item").expect("struct item");
        assert!(
            has_test_fn_attribute(sample_fn, rstest_src.as_bytes()),
            "#[rstest] fn detected"
        );
        assert!(
            !has_test_fn_attribute(not_fn, rstest_src.as_bytes()),
            "non-function item returns false"
        );

        let prod_src = "fn prod() {}";
        let prod_tree = parse_rust(prod_src);
        let prod_fn = find_first(prod_tree.root_node(), "function_item").expect("prod fn");
        assert!(
            !is_in_rust_test_code("src/lib.rs", prod_fn, prod_src.as_bytes()),
            "regular prod fn is not test code"
        );
        assert!(
            is_in_rust_test_code("tests/it.rs", prod_fn, prod_src.as_bytes()),
            "test path marks fn as test code"
        );
    }
}
