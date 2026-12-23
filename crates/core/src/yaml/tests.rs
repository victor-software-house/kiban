use serde_json::json;

use super::{parse_yaml_to_json, parse_yaml_to_json_strict};

#[test]
fn parses_nested_yaml_in_both_modes() {
    let src = "{name: kiban, count: 3, enabled: true, ratio: 0.5, items: [a, b]}";
    let expected = json!({
        "name": "kiban",
        "count": 3,
        "enabled": true,
        "ratio": 0.5,
        "items": ["a", "b"],
    });
    assert_eq!(
        parse_yaml_to_json(src).ok(),
        Some(expected.clone()),
        "lossy parser must convert nested YAML"
    );
    assert_eq!(
        parse_yaml_to_json_strict(src).ok(),
        Some(expected),
        "strict parser must convert nested YAML"
    );
}

#[test]
fn handles_empty_and_strict_rejections() {
    assert_eq!(
        parse_yaml_to_json("").ok(),
        Some(json!({})),
        "lossy empty YAML returns empty object"
    );
    assert_eq!(
        parse_yaml_to_json_strict("").ok(),
        Some(json!(null)),
        "strict empty YAML returns null"
    );
    assert!(
        parse_yaml_to_json_strict("a: .nan\n").is_err(),
        "strict mode must reject non-finite floats"
    );
    assert_eq!(
        parse_yaml_to_json("a: .nan\n").ok(),
        Some(json!({ "a": null })),
        "lossy mode maps non-finite floats to null"
    );
    assert!(
        parse_yaml_to_json_strict("{[1, 2]: val}").is_err(),
        "strict mode rejects non-string mapping keys"
    );
    assert!(
        parse_yaml_to_json("[invalid: yaml: [").is_err(),
        "malformed YAML returns error"
    );
    assert_eq!(
        parse_yaml_to_json("{1: one, true: yes}").ok(),
        Some(json!({ "1": "one", "true": "yes" })),
        "integer and boolean keys coerce to strings"
    );
}
