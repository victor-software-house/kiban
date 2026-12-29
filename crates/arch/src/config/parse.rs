//! JSON parsers for `kiban-arch` config sections.

use kiban_core::{error::KibanError, plan::Severity};
use serde_json::{Map, Value};

use super::{
    CargoFeatureConfig, ContainmentRule, DiffGuardConfig, FanCapOverride, ForbiddenRule,
    IndependenceRule, LayerSpec, ObservedConfig, ProtectedRule, RequiredRule, RuleExamples,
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
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let s = entry.as_str().ok_or_else(|| {
            KibanError::invalid_option("architecture", key, "entries must be strings")
        })?;
        out.push(s.to_owned());
    }
    Ok(out)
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

pub(super) fn parse_layers_list(raw: &Value) -> Result<Vec<LayerSpec>, KibanError> {
    let arr = raw
        .as_array()
        .ok_or_else(|| KibanError::Plan("layers must be a list".to_owned()))?;
    // Allow shorthand list of strings for a single anonymous layer stack.
    if arr.iter().all(Value::is_string) && !arr.is_empty() {
        return Ok(vec![LayerSpec {
            name: "layers".to_owned(),
            layers: parse_str_list(raw, "layers")?,
            container: None,
            ignore_imports: Vec::new(),
            because: None,
            examples: RuleExamples::default(),
            severity: Severity::Error,
        }]);
    }
    let mut out = Vec::with_capacity(arr.len());
    for (idx, entry) in arr.iter().enumerate() {
        let obj = as_obj(entry, "layers[]")?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map_or_else(|| format!("layers-{idx}"), str::to_owned);
        let layers = obj
            .get("layers")
            .ok_or_else(|| KibanError::Plan("layers[].layers required".to_owned()))
            .and_then(|v| parse_str_list(v, "layers[].layers"))?;
        let container = obj
            .get("container")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let ignore_imports = obj.get("ignore_imports").map_or(Ok(Vec::new()), |v| {
            parse_edge_pairs(v, "layers[].ignore_imports")
        })?;
        let because = obj
            .get("because")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let examples = parse_examples(obj.get("examples"))?;
        let severity = obj.get("severity").map_or(Ok(Severity::Error), |v| {
            parse_severity(v, "layers[].severity")
        })?;
        out.push(LayerSpec {
            name,
            layers,
            container,
            ignore_imports,
            because,
            examples,
            severity,
        });
    }
    Ok(out)
}

pub(super) fn parse_forbidden_list(raw: &Value) -> Result<Vec<ForbiddenRule>, KibanError> {
    let arr = raw
        .as_array()
        .ok_or_else(|| KibanError::Plan("forbidden must be a list".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, entry) in arr.iter().enumerate() {
        let obj = as_obj(entry, "forbidden[]")?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map_or_else(|| format!("forbidden-{idx}"), str::to_owned);
        let from = obj
            .get("from")
            .ok_or_else(|| KibanError::Plan("forbidden[].from required".to_owned()))
            .and_then(|v| parse_str_list(v, "forbidden[].from"))?;
        let to = obj
            .get("to")
            .ok_or_else(|| KibanError::Plan("forbidden[].to required".to_owned()))
            .and_then(|v| parse_str_list(v, "forbidden[].to"))?;
        let allow_indirect_imports = obj
            .get("allow_indirect_imports")
            .map_or(Ok(false), |v| parse_bool(v, "allow_indirect_imports"))?;
        let ignore_imports = obj.get("ignore_imports").map_or(Ok(Vec::new()), |v| {
            parse_edge_pairs(v, "forbidden[].ignore_imports")
        })?;
        let because = obj
            .get("because")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let examples = parse_examples(obj.get("examples"))?;
        let severity = obj.get("severity").map_or(Ok(Severity::Error), |v| {
            parse_severity(v, "forbidden[].severity")
        })?;
        out.push(ForbiddenRule {
            name,
            from,
            to,
            allow_indirect_imports,
            ignore_imports,
            because,
            examples,
            severity,
        });
    }
    Ok(out)
}

pub(super) fn parse_independence_list(raw: &Value) -> Result<Vec<IndependenceRule>, KibanError> {
    let arr = raw
        .as_array()
        .ok_or_else(|| KibanError::Plan("independence must be a list".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, entry) in arr.iter().enumerate() {
        let obj = as_obj(entry, "independence[]")?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map_or_else(|| format!("independence-{idx}"), str::to_owned);
        let modules = obj.get("modules").map_or(Ok(Vec::new()), |v| {
            parse_str_list(v, "independence[].modules")
        })?;
        let slice_pattern = obj
            .get("slice_pattern")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let ignore_imports = obj.get("ignore_imports").map_or(Ok(Vec::new()), |v| {
            parse_edge_pairs(v, "independence[].ignore_imports")
        })?;
        let because = obj
            .get("because")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let examples = parse_examples(obj.get("examples"))?;
        let severity = obj.get("severity").map_or(Ok(Severity::Error), |v| {
            parse_severity(v, "independence[].severity")
        })?;
        out.push(IndependenceRule {
            name,
            modules,
            slice_pattern,
            ignore_imports,
            because,
            examples,
            severity,
        });
    }
    Ok(out)
}

pub(super) fn parse_protected_list(raw: &Value) -> Result<Vec<ProtectedRule>, KibanError> {
    let arr = raw
        .as_array()
        .ok_or_else(|| KibanError::Plan("protected must be a list".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, entry) in arr.iter().enumerate() {
        let obj = as_obj(entry, "protected[]")?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map_or_else(|| format!("protected-{idx}"), str::to_owned);
        let root = obj
            .get("root")
            .and_then(Value::as_str)
            .ok_or_else(|| KibanError::Plan("protected[].root required".to_owned()))?
            .to_owned();
        let facade = obj
            .get("facade")
            .ok_or_else(|| KibanError::Plan("protected[].facade required".to_owned()))
            .and_then(|v| parse_str_list(v, "protected[].facade"))?;
        let ignore_imports = obj.get("ignore_imports").map_or(Ok(Vec::new()), |v| {
            parse_edge_pairs(v, "protected[].ignore_imports")
        })?;
        let because = obj
            .get("because")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let examples = parse_examples(obj.get("examples"))?;
        let severity = obj.get("severity").map_or(Ok(Severity::Error), |v| {
            parse_severity(v, "protected[].severity")
        })?;
        out.push(ProtectedRule {
            name,
            root,
            facade,
            ignore_imports,
            because,
            examples,
            severity,
        });
    }
    Ok(out)
}

pub(super) fn parse_required_list(raw: &Value) -> Result<Vec<RequiredRule>, KibanError> {
    let arr = raw
        .as_array()
        .ok_or_else(|| KibanError::Plan("required must be a list".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, entry) in arr.iter().enumerate() {
        let obj = as_obj(entry, "required[]")?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map_or_else(|| format!("required-{idx}"), str::to_owned);
        let from = obj
            .get("from")
            .ok_or_else(|| KibanError::Plan("required[].from required".to_owned()))
            .and_then(|v| parse_str_list(v, "required[].from"))?;
        let must_import = obj
            .get("must_import")
            .ok_or_else(|| KibanError::Plan("required[].must_import required".to_owned()))
            .and_then(|v| parse_str_list(v, "required[].must_import"))?;
        let because = obj
            .get("because")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let examples = parse_examples(obj.get("examples"))?;
        let severity = obj.get("severity").map_or(Ok(Severity::Error), |v| {
            parse_severity(v, "required[].severity")
        })?;
        out.push(RequiredRule {
            name,
            from,
            must_import,
            because,
            examples,
            severity,
        });
    }
    Ok(out)
}

pub(super) fn parse_fan_overrides(raw: &Value) -> Result<Vec<FanCapOverride>, KibanError> {
    let arr = raw
        .as_array()
        .ok_or_else(|| KibanError::Plan("max_fan_out_overrides must be a list".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let obj = as_obj(entry, "max_fan_out_overrides[]")?;
        let glob = obj
            .get("glob")
            .and_then(Value::as_str)
            .ok_or_else(|| KibanError::Plan("max_fan_out_overrides[].glob required".to_owned()))?
            .to_owned();
        let max_fan_out = obj
            .get("max_fan_out")
            .ok_or_else(|| {
                KibanError::Plan("max_fan_out_overrides[].max_fan_out required".to_owned())
            })
            .and_then(|v| parse_usize(v, "max_fan_out"))?;
        out.push(FanCapOverride { glob, max_fan_out });
    }
    Ok(out)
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

pub(super) fn parse_containment_rules(raw: &Value) -> Result<Vec<ContainmentRule>, KibanError> {
    let arr = raw
        .as_array()
        .ok_or_else(|| KibanError::Plan("containment.rules must be a list".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, entry) in arr.iter().enumerate() {
        let obj = as_obj(entry, "containment.rules[]")?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map_or_else(|| format!("containment-{idx}"), str::to_owned);
        let code = obj
            .get("code")
            .and_then(Value::as_str)
            .ok_or_else(|| KibanError::Plan("containment.rules[].code required".to_owned()))?
            .to_owned();
        let not_in = obj
            .get("not_in")
            .ok_or_else(|| KibanError::Plan("containment.rules[].not_in required".to_owned()))
            .and_then(|v| parse_str_list(v, "containment.rules[].not_in"))?;
        let allow = obj.get("allow").map_or(Ok(Vec::new()), |v| {
            parse_str_list(v, "containment.rules[].allow")
        })?;
        let tiers = if let Some(val) = obj.get("tiers") {
            let list = val.as_array().ok_or_else(|| {
                KibanError::invalid_option(
                    "containment.rules[]",
                    "tiers",
                    "must be a list of 1..=3",
                )
            })?;
            let mut parsed = Vec::with_capacity(list.len());
            for t in list {
                let n = t.as_u64().ok_or_else(|| {
                    KibanError::invalid_option("containment.rules[]", "tiers", "must be 1, 2, or 3")
                })?;
                if !(1..=3).contains(&n) {
                    return Err(KibanError::out_of_range(
                        "containment.rules[].tiers",
                        n,
                        "must be 1, 2, or 3",
                    ));
                }
                parsed.push(u8::try_from(n).unwrap_or(1));
            }
            parsed
        } else {
            vec![1, 2, 3]
        };
        let min_similarity = obj
            .get("min_similarity")
            .map_or(Ok(0.75), |v| {
                parse_pos_f64(v, "containment.rules[]", "min_similarity")
            })?
            .clamp(0.05, 1.0);
        let because = obj
            .get("because")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let on_idle = obj
            .get("on_idle")
            .map(|v| parse_severity(v, "containment.rules[].on_idle"))
            .transpose()?;
        let severity = obj.get("severity").map_or(Ok(Severity::Error), |v| {
            parse_severity(v, "containment.rules[].severity")
        })?;
        out.push(ContainmentRule {
            name,
            code,
            not_in,
            allow,
            tiers,
            min_similarity,
            because,
            on_idle,
            severity,
        });
    }
    Ok(out)
}
