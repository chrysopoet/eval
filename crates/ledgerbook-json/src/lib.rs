//! The JSON form of ledgerbook: the input of `record`, the output of `show`, and the stored form of
//! observations and conditions. Field names are part of the format. An unknown field is an error.

use std::fmt;

use ledgerbook::domain::{Conditions, Direction, Observation, Run, RunData, Value};
use serde_json::{json, Map, Value as Json};

#[derive(Debug, Clone, PartialEq)]
pub enum JsonError {
    /// The text is not a valid run. The detail is for people.
    Malformed(String),
    UnknownKind(String),
    UnknownDirection(String),
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(detail) => write!(f, "malformed run: {detail}"),
            Self::UnknownKind(kind) => write!(
                f,
                "unknown kind '{kind}' (expected number, flag, text or predicted)"
            ),
            Self::UnknownDirection(direction) => write!(
                f,
                "unknown direction '{direction}' (expected lower, higher or none)"
            ),
        }
    }
}

impl std::error::Error for JsonError {}

/// Reads a run from its JSON form. The text is kept as the run's raw input.
pub fn run_data_from_json(text: &str, recorded_at_ms: i64) -> Result<RunData, JsonError> {
    let root: Json = serde_json::from_str(text).map_err(|e| JsonError::Malformed(e.to_string()))?;
    let object = as_object(&root, "the run")?;
    reject_unknown(
        object,
        &["measurement", "group", "conditions", "observations"],
        "the run",
    )?;
    let measurement = string(object, "measurement", "the run")?;
    let group = match object.get("group") {
        None | Some(Json::Null) => None,
        Some(value) => Some(as_string(value, "group")?),
    };
    let conditions = conditions_from_json(object.get("conditions").unwrap_or(&Json::Null))?;
    let observations = observations_from_json(required(object, "observations", "the run")?)?;
    Ok(RunData {
        measurement,
        group,
        recorded_at_ms,
        conditions,
        observations,
        raw: Some(text.to_string()),
    })
}

/// A stored run in JSON form, as `show` prints it.
pub fn run_to_json(run: &Run) -> Json {
    json!({
        "id": run.id.0,
        "measurement": run.data.measurement,
        "group": run.data.group,
        "recorded_at_ms": run.data.recorded_at_ms,
        "conditions": conditions_to_json(&run.data.conditions),
        "observations": observations_to_json(&run.data.observations),
    })
}

pub fn conditions_to_json(conditions: &Conditions) -> Json {
    Json::Object(
        conditions
            .iter()
            .map(|(k, v)| (k.clone(), Json::String(v.clone())))
            .collect(),
    )
}

/// Reads conditions. Absent or `null` means none; every value must be a string.
pub fn conditions_from_json(value: &Json) -> Result<Conditions, JsonError> {
    match value {
        Json::Null => Ok(Conditions::new()),
        Json::Object(map) => map
            .iter()
            .map(|(k, v)| Ok((k.clone(), as_string(v, k)?)))
            .collect(),
        _ => Err(malformed("conditions must be an object")),
    }
}

pub fn observations_to_json(observations: &[Observation]) -> Json {
    Json::Array(observations.iter().map(observation_to_json).collect())
}

pub fn observations_from_json(value: &Json) -> Result<Vec<Observation>, JsonError> {
    let items = value
        .as_array()
        .ok_or_else(|| malformed("observations must be a list"))?;
    items.iter().map(observation_from_json).collect()
}

fn observation_to_json(observation: &Observation) -> Json {
    let name = &observation.name;
    match &observation.value {
        Value::Number {
            value,
            unit,
            better,
        } => json!({
            "name": name, "kind": "number", "value": value, "unit": unit, "better": direction_name(*better),
        }),
        Value::Flag(flag) => json!({ "name": name, "kind": "flag", "value": flag }),
        Value::Text(text) => json!({ "name": name, "kind": "text", "value": text }),
        Value::Predicted {
            predicted,
            measured,
            unit,
        } => json!({
            "name": name, "kind": "predicted", "predicted": predicted, "measured": measured, "unit": unit,
        }),
    }
}

fn observation_from_json(value: &Json) -> Result<Observation, JsonError> {
    let object = as_object(value, "an observation")?;
    let name = string(object, "name", "an observation")?;
    let what = format!("observation '{name}'");
    let kind = string(object, "kind", &what)?;
    let value = match kind.as_str() {
        "number" => {
            reject_unknown(object, &["name", "kind", "value", "unit", "better"], &what)?;
            Value::Number {
                value: number(object, "value", &what)?,
                unit: string(object, "unit", &what)?,
                better: direction(object.get("better"))?,
            }
        }
        "flag" => {
            reject_unknown(object, &["name", "kind", "value"], &what)?;
            let flag = required(object, "value", &what)?
                .as_bool()
                .ok_or_else(|| malformed(format!("{what}: value must be true or false")))?;
            Value::Flag(flag)
        }
        "text" => {
            reject_unknown(object, &["name", "kind", "value"], &what)?;
            Value::Text(string(object, "value", &what)?)
        }
        "predicted" => {
            reject_unknown(
                object,
                &["name", "kind", "predicted", "measured", "unit"],
                &what,
            )?;
            Value::Predicted {
                predicted: number(object, "predicted", &what)?,
                measured: number(object, "measured", &what)?,
                unit: string(object, "unit", &what)?,
            }
        }
        other => return Err(JsonError::UnknownKind(other.to_string())),
    };
    Ok(Observation { name, value })
}

fn direction(value: Option<&Json>) -> Result<Direction, JsonError> {
    match value {
        None | Some(Json::Null) => Ok(Direction::NoPreference),
        Some(Json::String(text)) => match text.as_str() {
            "lower" => Ok(Direction::LowerIsBetter),
            "higher" => Ok(Direction::HigherIsBetter),
            "none" => Ok(Direction::NoPreference),
            other => Err(JsonError::UnknownDirection(other.to_string())),
        },
        Some(_) => Err(malformed("better must be a string")),
    }
}

fn direction_name(direction: Direction) -> &'static str {
    match direction {
        Direction::LowerIsBetter => "lower",
        Direction::HigherIsBetter => "higher",
        Direction::NoPreference => "none",
    }
}

fn malformed(detail: impl Into<String>) -> JsonError {
    JsonError::Malformed(detail.into())
}

fn as_object<'a>(value: &'a Json, what: &str) -> Result<&'a Map<String, Json>, JsonError> {
    value
        .as_object()
        .ok_or_else(|| malformed(format!("{what} must be an object")))
}

fn reject_unknown(
    object: &Map<String, Json>,
    allowed: &[&str],
    what: &str,
) -> Result<(), JsonError> {
    match object.keys().find(|key| !allowed.contains(&key.as_str())) {
        Some(key) => Err(malformed(format!("{what} has an unknown field '{key}'"))),
        None => Ok(()),
    }
}

fn required<'a>(
    object: &'a Map<String, Json>,
    key: &str,
    what: &str,
) -> Result<&'a Json, JsonError> {
    object
        .get(key)
        .ok_or_else(|| malformed(format!("{what} is missing '{key}'")))
}

fn as_string(value: &Json, field: &str) -> Result<String, JsonError> {
    value
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| malformed(format!("'{field}' must be a string")))
}

fn string(object: &Map<String, Json>, key: &str, what: &str) -> Result<String, JsonError> {
    as_string(required(object, key, what)?, key)
}

fn number(object: &Map<String, Json>, key: &str, what: &str) -> Result<f64, JsonError> {
    required(object, key, what)?
        .as_f64()
        .ok_or_else(|| malformed(format!("{what}: '{key}' must be a number")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUN: &str = r#"{
        "measurement": "cold-load",
        "group": "devstral",
        "conditions": {"cache": "warm"},
        "observations": [
            {"name": "prompt_ms", "kind": "number", "value": 8944, "unit": "ms", "better": "lower"},
            {"name": "passed", "kind": "flag", "value": true},
            {"name": "answer", "kind": "text", "value": "ok"},
            {"name": "cold_ready", "kind": "predicted", "predicted": 2.0, "measured": 2.3, "unit": "s"}
        ]
    }"#;

    #[test]
    fn a_run_reads_all_four_kinds() {
        let data = run_data_from_json(RUN, 7).unwrap();
        assert_eq!(data.measurement, "cold-load");
        assert_eq!(data.group.as_deref(), Some("devstral"));
        assert_eq!(data.recorded_at_ms, 7);
        assert_eq!(
            data.conditions.get("cache").map(String::as_str),
            Some("warm")
        );
        assert_eq!(data.observations.len(), 4);
        assert_eq!(data.raw.as_deref(), Some(RUN));
    }

    #[test]
    fn observations_survive_a_round_trip() {
        let data = run_data_from_json(RUN, 0).unwrap();
        let back = observations_from_json(&observations_to_json(&data.observations)).unwrap();
        assert_eq!(back, data.observations);
    }

    #[test]
    fn an_unknown_field_is_an_error() {
        let text = r#"{"measurement":"m","observations":[],"colour":"red"}"#;
        assert!(matches!(
            run_data_from_json(text, 0),
            Err(JsonError::Malformed(_))
        ));
    }

    #[test]
    fn an_unknown_kind_is_its_own_error() {
        let text = r#"{"measurement":"m","observations":[{"name":"x","kind":"video","value":1}]}"#;
        assert_eq!(
            run_data_from_json(text, 0),
            Err(JsonError::UnknownKind("video".into()))
        );
    }

    #[test]
    fn an_unknown_direction_is_its_own_error() {
        let text = r#"{"measurement":"m","observations":[{"name":"x","kind":"number","value":1,"unit":"s","better":"up"}]}"#;
        assert_eq!(
            run_data_from_json(text, 0),
            Err(JsonError::UnknownDirection("up".into()))
        );
    }

    #[test]
    fn a_number_must_be_a_number() {
        let text = r#"{"measurement":"m","observations":[{"name":"x","kind":"number","value":"fast","unit":"s"}]}"#;
        assert!(matches!(
            run_data_from_json(text, 0),
            Err(JsonError::Malformed(_))
        ));
    }
}
