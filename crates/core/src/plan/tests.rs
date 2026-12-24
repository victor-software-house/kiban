use serde_json::json;

use super::{LspPolicyConfig, Plan};

#[test]
fn resolve_lsp_policy_applies_override_fields() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "lsp".to_owned(),
        json!({
            "debounce_ms": 500,
            "skip_peers_on_syntax_error": false,
        }),
    );
    assert_eq!(
        plan.resolve_lsp_policy(),
        LspPolicyConfig {
            debounce_ms: 500,
            skip_peers_on_syntax_error: false,
        }
    );
}

#[test]
fn resolve_tiebreak_config_applies_override_fields() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "baseline".to_owned(),
        json!({
            "dice_lcs_floor": 0.25,
            "line_weight": 0.7,
            "context_weight": 0.3,
        }),
    );
    let cfg = plan.resolve_tiebreak_config();
    assert_eq!(cfg.dice_lcs_floor.to_bits(), 0.25_f64.to_bits());
    assert_eq!(cfg.line_weight.to_bits(), 0.7_f64.to_bits());
    assert_eq!(cfg.context_weight.to_bits(), 0.3_f64.to_bits());
}
