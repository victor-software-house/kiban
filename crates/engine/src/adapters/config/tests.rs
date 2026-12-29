use kiban_core::plan::Plan;
use serde_json::json;

use super::shfmt_args;

#[test]
fn shfmt_args_ignores_single_mistyped_field_without_dropping_defaults() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "shfmt".to_owned(),
        json!({
            "simplify": "yes",
            "space_redirects": true,
        }),
    );

    let args = shfmt_args(&plan);
    assert_eq!(
        args,
        vec!["-i", "2", "-ci", "-sr"],
        "a single mistyped field must not discard defaults or valid sibling flags"
    );
}
