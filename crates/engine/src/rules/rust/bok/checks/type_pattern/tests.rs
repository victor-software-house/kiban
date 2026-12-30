use rstest::rstest;

use super::{is_struct_bok_required_for_option, type_pattern_matches};

#[rstest]
#[case::wildcard("_", "Option<u32>", true)]
#[case::tuple_wildcard("(_, _)", "(u8, u16)", true)]
#[case::tuple_single_match("(_,)", "(u8,)", true)]
#[case::tuple_single_vs_paren_mismatch("(_,)", "(u8)", false)]
#[case::paren_vs_tuple_single_mismatch("(_)", "(u8,)", false)]
#[case::tuple_with_array_shift("(_, _)", "([u8; 1 << 4], u16)", true)]
#[case::tuple_arity_mismatch("(_, _)", "(u8, u16, u32)", false)]
#[case::array_elem_wildcard("[_; 4]", "[u8; 4]", true)]
#[case::array_len_whitespace("[_; N+1]", "[u8; N + 1]", true)]
#[case::array_len_wildcard("[u8; _]", "[u8; 16]", true)]
#[case::nested_array("[[_; 2]; 4]", "[[u8; 2]; 4]", true)]
#[case::array_len_mismatch("[_; 8]", "[u8; 4]", false)]
#[case::slice_wildcard("[_]", "[u8]", true)]
#[case::ref_wildcard("&_", "&str", true)]
#[case::ref_mut_wildcard("&mut _", "&mut u8", true)]
#[case::ref_mut_mismatch("&mut _", "&u8", false)]
#[case::ref_lifetime_wildcard("&'_ [_]", "&'static [u8]", true)]
#[case::ptr_const_wildcard("*const _", "*const u8", true)]
#[case::ptr_mut_wildcard("*mut _", "*mut u8", true)]
#[case::ptr_mutability_mismatch("*const _", "*mut u8", false)]
#[case::ptr_nested("*const *mut _", "*const *mut u8", true)]
#[case::generic_nested("HashMap<String, Vec<_>>", "HashMap<String, Vec<u8>>", true)]
fn matches_nested_structural_patterns(
    #[case] pat: &str,
    #[case] actual: &str,
    #[case] expected: bool,
) {
    assert_eq!(type_pattern_matches(pat, actual), expected);
}

#[rstest]
#[case::tuple_match("#[bok(on((_, _), required))]", "Option<(u8, u16)>", true)]
#[case::array_match("#[bok(on([_; 4], required))]", "Option<[u8; 4]>", true)]
#[case::ref_mut_match("#[bok(on(&mut _, required))]", "Option<&mut u8>", true)]
#[case::ptr_const_match("#[bok(on(*const _, required))]", "Option<*const u8>", true)]
#[case::ptr_mut_match("#[bok(on(*mut _, required))]", "Option<*mut u8>", true)]
#[case::ptr_mismatch("#[bok(on(*const _, required))]", "Option<*mut u8>", false)]
#[case::ref_mismatch("#[bok(on(&mut _, required))]", "Option<&u8>", false)]
#[case::array_len_mismatch("#[bok(on([_; 8], required))]", "Option<[u8; 4]>", false)]
fn struct_attr_matches_option_signatures(
    #[case] attr: &str,
    #[case] field_sig: &str,
    #[case] expected: bool,
) {
    assert_eq!(is_struct_bok_required_for_option(attr, field_sig), expected);
}
