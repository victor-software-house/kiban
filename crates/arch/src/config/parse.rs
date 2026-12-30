//! JSON parsers for `kiban-arch` config sections.

use kiban_core::{error::KibanError, plan::Severity};
use serde_json::{Map, Value};

use super::{
    CargoFeatureConfig, ContainmentRule, DiffGuardConfig, FanCapOverride, ForbiddenRule,
    IndependenceRule, LayerSpec, ObservedConfig, ProtectedRule, RequiredRule, RuleExamples,
    RuleMeta,
};

pub(super) fn as_obj<'a>(raw: &'a Value, ctx: &str) -> Result<&'a Map<String, Value>, KibanError> {
    raw.as_object()
        .ok_or_else(|| KibanError::invalid_option("architecture", ctx, "must be a table"))
}

pub(super) fn parse_bool(raw: &Value, key: &str) -> Result<bool, KibanError> {
    raw.as_bool()
        .ok_or_else(|| KibanError::invalid_option("architecture", key, "must be a boolean"))
}

pub(super) fn parse_pos_f64(raw: &Value, section: &str, key: &str) -> Result<f64, KibanError> {
    let val = raw
        .as_f64()
        .ok_or_else(|| KibanError::invalid_option(section, key, "must be a number"))?;
    if !val.is_finite() || val <= 0.0 {
        return Err(KibanError::out_of_range(
            format!("{section}.{key}"),
            val,
            "must be > 0",
        ));
    }
    Ok(val)
}

fn parse_usize(raw: &Value, key: &str) -> Result<usize, KibanError> {
    let n = raw.as_u64().ok_or_else(|| {
        KibanError::invalid_option("architecture", key, "must be a non-negative integer")
    })?;
    usize::try_from(n)
        .map_err(|err| KibanError::invalid_option("architecture", key, err.to_string()))
}

pub(super) fn parse_opt_usize(raw: &Value, key: &str) -> Result<Option<usize>, KibanError> {
    if raw.is_null() {
        return Ok(None);
    }
    parse_usize(raw, key).map(Some)
}

pub(super) fn parse_severity(raw: &Value, key: &str) -> Result<Severity, KibanError> {
    let text = raw.as_str().ok_or_else(|| {
        KibanError::invalid_option("architecture", key, "must be a severity string")
    })?;
    match text {
        "error" => Ok(Severity::Error),
        "warn" | "warning" => Ok(Severity::Warn),
        "off" | "ignore" => Ok(Severity::Off),
        other => Err(KibanError::invalid_setting(
            key,
            other,
            "error, warn, or off",
        )),
    }
}

pub(super) fn parse_str_list(raw: &Value, key: &str) -> Result<Vec<String>, KibanError> {
    let arr = raw
        .as_array()
        .ok_or_else(|| KibanError::invalid_option("architecture", key, "must be a string list"))?;
    arr.iter()
        .map(|entry| {
            entry.as_str().map(str::to_owned).ok_or_else(|| {
                KibanError::invalid_option("architecture", key, "entries must be strings")
            })
        })
        .collect()
}

fn parse_edge_pair(raw: &Value, key: &str) -> Result<(String, String), KibanError> {
    match raw {
        Value::String(text) => text
            .split_once("->")
            .map(|(lhs, rhs)| (lhs.trim().to_owned(), rhs.trim().to_owned())),
        Value::Array(arr) => match arr.as_slice() {
            [Value::String(a), Value::String(b)] => Some((a.clone(), b.clone())),
            _ => None,
        },
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => None,
    }
    .ok_or_else(|| {
        KibanError::invalid_option(
            "architecture",
            key,
            r#"entry must be "src -> dst" or { src, dst }"#,
        )
    })
}

fn parse_edge_pairs(raw: &Value, key: &str) -> Result<Vec<(String, String)>, KibanError> {
    let arr = raw.as_array().ok_or_else(|| {
        KibanError::invalid_option("architecture", key, "must be a list of edge pairs")
    })?;
    arr.iter()
        .map(|entry| parse_edge_pair(entry, key))
        .collect()
}

fn parse_examples(raw: Option<&Value>) -> Result<RuleExamples, KibanError> {
    let Some(val) = raw else {
        return Ok(RuleExamples::default());
    };
    let obj = as_obj(val, "examples")?;
    let allow = obj
        .get("allow")
        .map_or(Ok(Vec::new()), |v| parse_edge_pairs(v, "examples.allow"))?;
    let deny = obj
        .get("deny")
        .map_or(Ok(Vec::new()), |v| parse_edge_pairs(v, "examples.deny"))?;
    Ok(RuleExamples { allow, deny })
}

fn parse_rule_list<T>(
    raw: &Value,
    section: &str,
    mut parse_entry: impl FnMut(usize, &Map<String, Value>) -> Result<T, KibanError>,
) -> Result<Vec<T>, KibanError> {
    let arr = raw
        .as_array()
        .ok_or_else(|| KibanError::invalid_option("architecture", section, "must be a list"))?;
    let entry_ctx = format!("{section}[]");
    arr.iter()
        .enumerate()
        .map(|(idx, entry)| parse_entry(idx, as_obj(entry, &entry_ctx)?))
        .collect()
}

fn parse_rule_meta(
    obj: &Map<String, Value>,
    section: &str,
    default_prefix: &str,
    idx: usize,
) -> Result<RuleMeta, KibanError> {
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map_or_else(|| format!("{default_prefix}-{idx}"), str::to_owned);
    let because = obj
        .get("because")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let severity = obj.get("severity").map_or(Ok(Severity::Error), |v| {
        parse_severity(v, &format!("{section}[].severity"))
    })?;
    Ok(RuleMeta {
        name,
        because,
        severity,
    })
}

fn required_str(
    obj: &Map<String, Value>,
    section: &str,
    field: &str,
) -> Result<String, KibanError> {
    obj.get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            KibanError::invalid_option("architecture", format!("{section}[].{field}"), "required")
        })
}

fn required_str_list(
    obj: &Map<String, Value>,
    section: &str,
    field: &str,
) -> Result<Vec<String>, KibanError> {
    let key = format!("{section}[].{field}");
    obj.get(field)
        .ok_or_else(|| KibanError::invalid_option("architecture", key.as_str(), "required"))
        .and_then(|v| parse_str_list(v, &key))
}

fn optional_str_list(
    obj: &Map<String, Value>,
    section: &str,
    field: &str,
) -> Result<Vec<String>, KibanError> {
    let key = format!("{section}[].{field}");
    obj.get(field)
        .map_or(Ok(Vec::new()), |v| parse_str_list(v, &key))
}

fn optional_ignore_imports(
    obj: &Map<String, Value>,
    section: &str,
) -> Result<Vec<(String, String)>, KibanError> {
    let key = format!("{section}[].ignore_imports");
    obj.get("ignore_imports")
        .map_or(Ok(Vec::new()), |v| parse_edge_pairs(v, &key))
}

fn optional_str(obj: &Map<String, Value>, field: &str) -> Option<String> {
    obj.get(field).and_then(Value::as_str).map(str::to_owned)
}

pub(super) fn parse_layers_list(raw: &Value) -> Result<Vec<LayerSpec>, KibanError> {
    let arr = raw
        .as_array()
        .ok_or_else(|| KibanError::Plan("layers must be a list".to_owned()))?;
    // Allow shorthand list of strings for a single anonymous layer stack.
    if arr.iter().all(Value::is_string) && !arr.is_empty() {
        return Ok(vec![LayerSpec {
            meta: RuleMeta::builder().name("layers").build(),
            layers: parse_str_list(raw, "layers")?,
            container: None,
            ignore_imports: Vec::new(),
            examples: RuleExamples::default(),
        }]);
    }
    parse_rule_list(raw, "layers", |idx, obj| {
        Ok(LayerSpec {
            meta: parse_rule_meta(obj, "layers", "layers", idx)?,
            layers: required_str_list(obj, "layers", "layers")?,
            container: optional_str(obj, "container"),
            ignore_imports: optional_ignore_imports(obj, "layers")?,
            examples: parse_examples(obj.get("examples"))?,
        })
    })
}

pub(super) fn parse_forbidden_list(raw: &Value) -> Result<Vec<ForbiddenRule>, KibanError> {
    parse_rule_list(raw, "forbidden", |idx, obj| {
        Ok(ForbiddenRule {
            meta: parse_rule_meta(obj, "forbidden", "forbidden", idx)?,
            from: required_str_list(obj, "forbidden", "from")?,
            to: required_str_list(obj, "forbidden", "to")?,
            allow_indirect_imports: obj
                .get("allow_indirect_imports")
                .map_or(Ok(false), |v| parse_bool(v, "allow_indirect_imports"))?,
            ignore_imports: optional_ignore_imports(obj, "forbidden")?,
            examples: parse_examples(obj.get("examples"))?,
        })
    })
}

pub(super) fn parse_independence_list(raw: &Value) -> Result<Vec<IndependenceRule>, KibanError> {
    parse_rule_list(raw, "independence", |idx, obj| {
        Ok(IndependenceRule {
            meta: parse_rule_meta(obj, "independence", "independence", idx)?,
            modules: optional_str_list(obj, "independence", "modules")?,
            slice_pattern: optional_str(obj, "slice_pattern"),
            ignore_imports: optional_ignore_imports(obj, "independence")?,
            examples: parse_examples(obj.get("examples"))?,
        })
    })
}

pub(super) fn parse_protected_list(raw: &Value) -> Result<Vec<ProtectedRule>, KibanError> {
    parse_rule_list(raw, "protected", |idx, obj| {
        Ok(ProtectedRule {
            meta: parse_rule_meta(obj, "protected", "protected", idx)?,
            root: required_str(obj, "protected", "root")?,
            facade: required_str_list(obj, "protected", "facade")?,
            ignore_imports: optional_ignore_imports(obj, "protected")?,
            examples: parse_examples(obj.get("examples"))?,
        })
    })
}

pub(super) fn parse_required_list(raw: &Value) -> Result<Vec<RequiredRule>, KibanError> {
    parse_rule_list(raw, "required", |idx, obj| {
        Ok(RequiredRule {
            meta: parse_rule_meta(obj, "required", "required", idx)?,
            from: required_str_list(obj, "required", "from")?,
            must_import: required_str_list(obj, "required", "must_import")?,
            examples: parse_examples(obj.get("examples"))?,
        })
    })
}

pub(super) fn parse_fan_overrides(raw: &Value) -> Result<Vec<FanCapOverride>, KibanError> {
    parse_rule_list(raw, "max_fan_out_overrides", |_, obj| {
        let glob = required_str(obj, "max_fan_out_overrides", "glob")?;
        let max_fan_out = obj
            .get("max_fan_out")
            .ok_or_else(|| {
                KibanError::Plan("max_fan_out_overrides[].max_fan_out required".to_owned())
            })
            .and_then(|v| parse_usize(v, "max_fan_out"))?;
        Ok(FanCapOverride { glob, max_fan_out })
    })
}

pub(super) fn apply_cargo_features(
    cfg: &mut CargoFeatureConfig,
    raw: &Value,
) -> Result<(), KibanError> {
    let obj = as_obj(raw, "cargo_features")?;
    for (key, val) in obj {
        match key.as_str() {
            "detect_cycles" => cfg.detect_cycles = parse_bool(val, key)?,
            "test_feature_patterns" => cfg.test_feature_patterns = parse_str_list(val, key)?,
            "severity" => cfg.severity = parse_severity(val, key)?,
            other => {
                return Err(KibanError::unknown_option("cargo_features", other));
            }
        }
    }
    Ok(())
}

pub(super) fn apply_observed(cfg: &mut ObservedConfig, raw: &Value) -> Result<(), KibanError> {
    let obj = as_obj(raw, "observed")?;
    for (key, val) in obj {
        match key.as_str() {
            "enabled" => cfg.enabled = parse_bool(val, key)?,
            "depth" => cfg.depth = parse_usize(val, key)?.max(1),
            "severity" => cfg.severity = parse_severity(val, key)?,
            other => {
                return Err(KibanError::unknown_option("observed", other));
            }
        }
    }
    Ok(())
}

pub(super) fn apply_diff_guard(cfg: &mut DiffGuardConfig, raw: &Value) -> Result<(), KibanError> {
    let obj = as_obj(raw, "diff_guard")?;
    for (key, val) in obj {
        match key.as_str() {
            "enabled" => cfg.enabled = parse_bool(val, key)?,
            "disable_patterns" => cfg.disable_patterns = parse_str_list(val, key)?,
            "skipped_test_patterns" => cfg.skipped_test_patterns = parse_str_list(val, key)?,
            "guard_config_weakening" => cfg.guard_config_weakening = parse_bool(val, key)?,
            "severity" => cfg.severity = parse_severity(val, key)?,
            other => {
                return Err(KibanError::unknown_option("diff_guard", other));
            }
        }
    }
    Ok(())
}

fn parse_containment_tiers(raw: &Value) -> Result<Vec<u8>, KibanError> {
    let list = raw.as_array().ok_or_else(|| {
        KibanError::invalid_option("containment.rules[]", "tiers", "must be a list of 1..=3")
    })?;
    list.iter()
        .map(|entry| {
            let n = entry.as_u64().ok_or_else(|| {
                KibanError::invalid_option("containment.rules[]", "tiers", "must be 1, 2, or 3")
            })?;
            u8::try_from(n)
                .ok()
                .filter(|tier| (1..=3).contains(tier))
                .ok_or_else(|| {
                    KibanError::out_of_range("containment.rules[].tiers", n, "must be 1, 2, or 3")
                })
        })
        .collect()
}

pub(super) fn parse_containment_rules(raw: &Value) -> Result<Vec<ContainmentRule>, KibanError> {
    parse_rule_list(raw, "containment.rules", |idx, obj| {
        let min_similarity = obj
            .get("min_similarity")
            .map_or(Ok(0.75), |v| {
                parse_pos_f64(v, "containment.rules[]", "min_similarity")
            })?
            .clamp(0.05, 1.0);
        let on_idle = obj
            .get("on_idle")
            .map(|v| parse_severity(v, "containment.rules[].on_idle"))
            .transpose()?;
        Ok(ContainmentRule {
            meta: parse_rule_meta(obj, "containment.rules", "containment", idx)?,
            code: required_str(obj, "containment.rules", "code")?,
            not_in: required_str_list(obj, "containment.rules", "not_in")?,
            allow: optional_str_list(obj, "containment.rules", "allow")?,
            tiers: obj
                .get("tiers")
                .map_or_else(|| Ok(vec![1, 2, 3]), parse_containment_tiers)?,
            min_similarity,
            on_idle,
        })
    })
}
