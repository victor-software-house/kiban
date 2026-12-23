use kiban_core::plan::{Plan, Severity};
use serde_json::json;

use super::ArchConfig;

#[test]
fn arch_config_parses_all_sections_and_rejects_unknown_keys() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "architecture".to_owned(),
        json!({
            "layers": ["cli", "engine", "core"],
            "forbidden": [{
                "name": "no-ui-to-db",
                "from": ["src/ui/**"],
                "to": ["src/db/**"],
                "allow_indirect_imports": true,
                "ignore_imports": ["src/ui/seed.rs -> src/db/seed.rs"],
                "because": "UI reads through services.",
                "examples": {
                    "allow": ["src/service/a.rs -> src/db/b.rs"],
                    "deny": ["src/ui/a.rs -> src/db/b.rs"]
                }
            }],
            "independence": [{
                "name": "feature-slices",
                "slice_pattern": "src/features/([^/]+)/.*"
            }],
            "on_stale_waiver": "warn",
            "max_fan_out": 8,
            "max_fan_out_overrides": [{ "glob": "src/facade/**", "max_fan_out": 20 }],
            "enforce_sdp": true,
            "require_evidence": true,
            "observed": { "enabled": true, "depth": 3, "severity": "error" }
        }),
    );
    plan.overrides.insert(
        "containment".to_owned(),
        json!({
            "on_idle": "warn",
            "rules": [{
                "name": "auth-verifier",
                "code": "crates/auth/src/verify.rs#verify_*",
                "not_in": ["crates/public/**"],
                "allow": ["crates/auth/tests/**"],
                "tiers": [1, 2],
                "min_similarity": 0.90,
                "on_idle": "error",
                "because": "Keep token checks in crates/auth."
            }]
        }),
    );
    plan.overrides.insert(
        "docs/line-anchor".to_owned(),
        json!({
            "enabled": true,
            "globs": ["openspec/**/*.md"],
            "severity": "warn"
        }),
    );

    let cfg = ArchConfig::from_plan(&plan).expect("parse valid arch config");
    assert_eq!(cfg.layers.len(), 1, "shorthand layer stack parsed");
    assert_eq!(cfg.forbidden.len(), 1, "forbidden rule parsed");
    assert_eq!(cfg.independence.len(), 1, "slice rule parsed");
    assert_eq!(cfg.on_stale_waiver, Severity::Warn, "stale waiver severity");
    assert_eq!(cfg.max_fan_out, Some(8), "global fan-out cap");
    assert_eq!(cfg.max_fan_out_overrides.len(), 1, "glob fan-out override");
    assert!(cfg.enforce_sdp, "SDP enabled");
    assert!(cfg.require_evidence, "require_evidence enabled");
    assert_eq!(cfg.observed.depth, 3, "observed depth");
    assert_eq!(cfg.containment.rules.len(), 1, "containment rule parsed");
    assert_eq!(
        cfg.containment.rules.first().map(|r| r.tiers.as_slice()),
        Some([1, 2].as_slice()),
        "containment tiers parsed"
    );
    assert_eq!(cfg.line_anchor.severity, Severity::Warn, "anchor severity");

    plan.overrides
        .insert("architecture".to_owned(), json!({ "bogus_key": true }));
    assert!(
        ArchConfig::from_plan(&plan).is_err(),
        "unknown architecture key must fail"
    );
}
