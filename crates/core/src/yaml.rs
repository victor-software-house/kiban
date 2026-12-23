//! Single YAML-to-JSON bridge isolating `saphyr` inside `kiban-core`.

#[cfg(test)]
mod tests;

use saphyr::{LoadableYamlNode as _, Scalar, Yaml};
use serde_json::{Map, Number, Value};

use crate::error::KibanError;

#[derive(Clone, Copy, PartialEq, Eq)]
enum YamlMode {
    Lossy,
    Strict,
}

/// Parses the first YAML document in `raw` into a JSON [`Value`], skipping
/// non-string mapping keys and mapping aliases or bad values to `null`.
///
/// Empty YAML inputs return an empty JSON object.
///
/// # Errors
///
/// Returns [`KibanError::Eval`] when `raw` is not valid YAML.
pub fn parse_yaml_to_json(raw: &str) -> Result<Value, KibanError> {
    let docs = Yaml::load_from_str(raw)
        .map_err(|err| KibanError::Eval(format!("invalid YAML document: {err}")))?;
    let Some(first) = docs.first() else {
        return Ok(Value::Object(Map::new()));
    };
    yaml_to_json(first, YamlMode::Lossy)
}

/// Parses the first YAML document in `raw` into a JSON [`Value`], rejecting
/// non-string mapping keys, YAML aliases, non-finite floats, and bad values.
///
/// Empty YAML inputs return `Value::Null`.
///
/// # Errors
///
/// Returns [`KibanError::Eval`] when `raw` is invalid YAML or contains
/// unsupported constructs.
pub fn parse_yaml_to_json_strict(raw: &str) -> Result<Value, KibanError> {
    let docs =
        Yaml::load_from_str(raw).map_err(|err| KibanError::Eval(format!("invalid YAML: {err}")))?;
    let Some(first) = docs.first() else {
        return Ok(Value::Null);
    };
    yaml_to_json(first, YamlMode::Strict)
}

fn yaml_scalar_key(node: &Yaml<'_>) -> Option<String> {
    match node {
        Yaml::Value(Scalar::String(s)) => Some(s.as_ref().to_owned()),
        Yaml::Value(Scalar::Integer(n)) => Some(n.to_string()),
        Yaml::Value(Scalar::Boolean(b)) => Some(b.to_string()),
        Yaml::Representation(raw, _, _) => Some(raw.as_ref().to_owned()),
        Yaml::Value(Scalar::Null | Scalar::FloatingPoint(_))
        | Yaml::Sequence(_)
        | Yaml::Mapping(_)
        | Yaml::Tagged(_, _)
        | Yaml::Alias(_)
        | Yaml::BadValue => None,
    }
}

fn yaml_to_json(node: &Yaml<'_>, mode: YamlMode) -> Result<Value, KibanError> {
    match node {
        Yaml::Value(scalar) => scalar_to_json(scalar, mode),
        Yaml::Representation(raw, _, _) => Ok(Value::String(raw.as_ref().to_owned())),
        Yaml::Sequence(items) => {
            let mut arr = Vec::with_capacity(items.len());
            for item in items {
                arr.push(yaml_to_json(item, mode)?);
            }
            Ok(Value::Array(arr))
        }
        Yaml::Mapping(entries) => {
            let mut map = Map::with_capacity(entries.len());
            for (k, v) in entries {
                if let Some(key) = yaml_scalar_key(k) {
                    map.insert(key, yaml_to_json(v, mode)?);
                } else if mode == YamlMode::Strict {
                    return Err(KibanError::Eval(
                        "unsupported non-string YAML mapping key".to_owned(),
                    ));
                }
            }
            Ok(Value::Object(map))
        }
        Yaml::Tagged(_, inner) => yaml_to_json(inner, mode),
        Yaml::Alias(_) | Yaml::BadValue => match mode {
            YamlMode::Strict => Err(KibanError::Eval(
                "unsupported YAML alias or invalid node".to_owned(),
            )),
            YamlMode::Lossy => Ok(Value::Null),
        },
    }
}

fn scalar_to_json(scalar: &Scalar<'_>, mode: YamlMode) -> Result<Value, KibanError> {
    match scalar {
        Scalar::Null => Ok(Value::Null),
        Scalar::Boolean(flag) => Ok(Value::Bool(*flag)),
        Scalar::Integer(n) => Ok(Value::Number((*n).into())),
        Scalar::FloatingPoint(f) => Number::from_f64(f.into_inner()).map_or_else(
            || match mode {
                YamlMode::Strict => Err(KibanError::Eval(
                    "non-finite floating-point value in YAML".to_owned(),
                )),
                YamlMode::Lossy => Ok(Value::Null),
            },
            |num| Ok(Value::Number(num)),
        ),
        Scalar::String(s) => Ok(Value::String(s.as_ref().to_owned())),
    }
}
