use kiban_core::plan::Plan;
use rstest::rstest;
use serde_json::{Value, json};

use super::shfmt_args;

#[rstest]
#[case::mistyped_optional_preserves_defaults_and_siblings(
    json!({ "simplify": "yes", "space_redirects": true }),
    &["-i", "2", "-ci", "-sr"],
)]
#[case::mistyped_defaulted_fields_preserve_packaged_defaults(
    json!({ "indent": "four", "case_indent": "yes" }),
    &["-i", "2", "-ci"],
)]
#[case::explicit_valid_overrides_replace_packaged_defaults(
    json!({ "indent": 4, "case_indent": false }),
    &["-i", "4"],
)]
fn shfmt_args_resolves_overrides_over_packaged_defaults(
    #[case] override_val: Value,
    #[case] expected: &[&str],
) {
    let mut plan = Plan::default();
    plan.overrides.insert("shfmt".to_owned(), override_val);

    let args = shfmt_args(&plan);
    let expected: Vec<String> = expected.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(args, expected, "resolved shfmt CLI flags");
}
