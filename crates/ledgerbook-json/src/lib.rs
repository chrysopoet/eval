//! The JSON form of ledgerbook: the input of `record`, the output of `show`, and the stored form of
//! observations and conditions. Field names are part of the format. An unknown field is an error.

// Every public item is documented: a product that depends on ledgerbook reads this API in rustdoc.
#![warn(missing_docs)]

use std::fmt;

use ledgerbook::domain::MAX_NAME_LEN;

use ledgerbook::domain::{Conditions, Direction, Kind, Observation, Run, RunData, Value};
use serde_json::{json, Map, Value as Json};

#[derive(Debug, Clone, PartialEq)]
/// Why a run could not be read from JSON.
pub enum JsonError {
    /// The text is not a valid run. The detail is for people.
    Malformed(String),
    /// The kind is not one the format has.
    UnknownKind {
        /// Which observation carried the unknown kind.
        observation: String,
        /// The kind as written.
        kind: String,
    },
    /// `better` is not `lower`, `higher` or `none`.
    UnknownDirection {
        /// Which observation carried the unknown direction.
        observation: String,
        /// The direction as written.
        direction: String,
    },
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(detail) => write!(f, "malformed run: {detail}"),
            Self::UnknownKind { observation, kind } => write!(
                f,
                "{observation}: unknown kind '{kind}' (expected number, flag, text or predicted)"
            ),
            Self::UnknownDirection {
                observation,
                direction,
            } => write!(
                f,
                "{observation}: unknown direction '{direction}' (expected lower, higher or none)"
            ),
        }
    }
}

impl std::error::Error for JsonError {}

/// The kinds a run's observations may have, as their JSON names.
pub const KINDS: &[&str] = &["number", "flag", "text", "predicted"];
/// The values of `better`, as their JSON names.
pub const DIRECTIONS: &[&str] = &["lower", "higher", "none"];

/// The JSON name of a kind, one of [`KINDS`].
pub fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Number => KINDS[0],
        Kind::Flag => KINDS[1],
        Kind::Text => KINDS[2],
        Kind::Predicted => KINDS[3],
    }
}

const RUN_FIELDS: &[&str] = &[
    "measurement",
    "group",
    "recorded_at_ms",
    "conditions",
    "observations",
];
const NUMBER_FIELDS: &[&str] = &["name", "kind", "value", "unit", "better"];
const FLAG_FIELDS: &[&str] = &["name", "kind", "value"];
const TEXT_FIELDS: &[&str] = &["name", "kind", "value"];
const PREDICTED_FIELDS: &[&str] = &["name", "kind", "predicted", "measured", "unit"];

/// Reads a run from its JSON form. The text is kept as the run's raw input. The run is stamped with
/// its own `recorded_at_ms` when it gives one, such as a run measured earlier and imported now, and
/// with `now_ms` when it does not.
pub fn run_data_from_json(text: &str, now_ms: i64) -> Result<RunData, JsonError> {
    let root: Json = serde_json::from_str(text).map_err(|e| JsonError::Malformed(e.to_string()))?;
    let object = as_object(&root, "the run")?;
    reject_unknown(object, RUN_FIELDS, "the run")?;
    let measurement = string(object, "measurement", "the run")?;
    let group = match object.get("group") {
        None | Some(Json::Null) => None,
        Some(value) => Some(as_string(value, "group")?),
    };
    let recorded_at_ms = match object.get("recorded_at_ms") {
        None | Some(Json::Null) => now_ms,
        Some(value) => value.as_i64().filter(|ms| *ms >= 0).ok_or_else(|| {
            malformed(
                "recorded_at_ms must be a whole number of milliseconds since 1970, not negative",
            )
        })?,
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

/// The conditions as a JSON object of strings.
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
            .map(|(k, v)| Ok((k.clone(), as_string(v, &format!("conditions.{k}"))?)))
            .collect(),
        _ => Err(malformed("conditions must be an object")),
    }
}

/// The observations as a JSON list, in the form the input reads.
pub fn observations_to_json(observations: &[Observation]) -> Json {
    Json::Array(observations.iter().map(observation_to_json).collect())
}

/// Reads a JSON list of observations. An unknown field, kind or direction is an error.
pub fn observations_from_json(value: &Json) -> Result<Vec<Observation>, JsonError> {
    let items = value
        .as_array()
        .ok_or_else(|| malformed("observations must be a list"))?;
    items
        .iter()
        .enumerate()
        .map(|(index, item)| observation_from_json(index, item))
        .collect()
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

fn observation_from_json(index: usize, value: &Json) -> Result<Observation, JsonError> {
    let slot = format!("observations[{index}]");
    let object = as_object(value, &slot)?;
    let name = string(object, "name", &slot)?;
    let what = format!("observations[{index}] ('{name}')");
    let kind = string(object, "kind", &what)?;
    let value = match kind.as_str() {
        "number" => {
            reject_unknown(object, NUMBER_FIELDS, &what)?;
            Value::Number {
                value: number(object, "value", &what)?,
                unit: string(object, "unit", &what)?,
                better: direction(object.get("better"), &what)?,
            }
        }
        "flag" => {
            reject_unknown(object, FLAG_FIELDS, &what)?;
            let flag = required(object, "value", &what)?
                .as_bool()
                .ok_or_else(|| malformed(format!("{what}: value must be true or false")))?;
            Value::Flag(flag)
        }
        "text" => {
            reject_unknown(object, TEXT_FIELDS, &what)?;
            Value::Text(string(object, "value", &what)?)
        }
        "predicted" => {
            reject_unknown(object, PREDICTED_FIELDS, &what)?;
            Value::Predicted {
                predicted: number(object, "predicted", &what)?,
                measured: number(object, "measured", &what)?,
                unit: string(object, "unit", &what)?,
            }
        }
        other => {
            return Err(JsonError::UnknownKind {
                observation: what,
                kind: other.to_string(),
            });
        }
    };
    Ok(Observation { name, value })
}

fn direction(value: Option<&Json>, what: &str) -> Result<Direction, JsonError> {
    match value {
        None | Some(Json::Null) => Ok(Direction::NoPreference),
        Some(Json::String(text)) => match text.as_str() {
            "lower" => Ok(Direction::LowerIsBetter),
            "higher" => Ok(Direction::HigherIsBetter),
            "none" => Ok(Direction::NoPreference),
            other => Err(JsonError::UnknownDirection {
                observation: what.to_string(),
                direction: other.to_string(),
            }),
        },
        Some(_) => Err(malformed(format!("{what}: 'better' must be a string"))),
    }
}

/// The JSON name of a direction, one of [`DIRECTIONS`].
pub fn direction_name(direction: Direction) -> &'static str {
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
    required(object, key, what)?
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| malformed(format!("{what}: '{key}' must be a string")))
}

fn number(object: &Map<String, Json>, key: &str, what: &str) -> Result<f64, JsonError> {
    required(object, key, what)?
        .as_f64()
        .ok_or_else(|| malformed(format!("{what}: '{key}' must be a number")))
}

/// The JSON Schema (draft 2020-12) of a run as `record` and `run` read it. It is generated from the
/// same field lists and kinds the parser checks, so the two cannot disagree (see the tests).
pub fn input_schema() -> Json {
    let nullable = |schema: Json| json!({ "anyOf": [{ "type": "null" }, schema] });
    let directions = json!({ "enum": DIRECTIONS });
    let observation_fields = |kind: &str, required: Json, extra: Json| {
        let mut properties = json!({
            "name": { "type": "string", "maxLength": MAX_NAME_LEN, "pattern": name_pattern() },
            "kind": { "const": kind },
        });
        if let (Json::Object(props), Json::Object(more)) = (&mut properties, extra) {
            props.extend(more);
        }
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        })
    };
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "ledgerbook run",
        "description": "One measurement run. `record` reads it from a file or standard input; `run` reads it from the command's standard output.",
        "type": "object",
        "required": ["measurement", "observations"],
        "additionalProperties": false,
        "properties": {
            "measurement": { "type": "string", "maxLength": MAX_NAME_LEN, "pattern": name_pattern(), "description": format!("What was measured. Letters, digits, '_', '-' and '.', up to {MAX_NAME_LEN} characters.") },
            "group": nullable(json!({ "type": "string", "maxLength": MAX_NAME_LEN, "pattern": name_pattern(), "description": "Runs that repeat one measurement under the same conditions. Omit for none." })),
            "recorded_at_ms": nullable(json!({ "type": "integer", "minimum": 0, "maximum": i64::MAX, "description": "When the run was measured, in milliseconds since 1970, for a run recorded later, such as an import. Omit for the time it is recorded." })),
            "conditions": nullable(json!({
                "type": "object",
                "propertyNames": { "maxLength": MAX_NAME_LEN, "pattern": name_pattern() },
                "additionalProperties": { "type": "string" },
                "description": "Facts that can change the result, such as the cache state. Values are strings.",
            })),
            "observations": {
                "type": "array",
                "minItems": 1,
                "items": { "$ref": "#/$defs/observation" },
            },
        },
        "$defs": {
            "observation": {
                "description": "One value the run produced. `kind` says what the value means.",
                "oneOf": [
                    observation_fields("number",
                        json!(["name", "kind", "value", "unit"]),
                        json!({
                            "value": { "type": "number" },
                            "unit": { "type": "string", "pattern": "\\S" },
                            "better": nullable(directions),
                        })),
                    observation_fields("flag",
                        json!(["name", "kind", "value"]),
                        json!({ "value": { "type": "boolean" } })),
                    observation_fields("text",
                        json!(["name", "kind", "value"]),
                        json!({ "value": { "type": "string" } })),
                    observation_fields("predicted",
                        json!(["name", "kind", "predicted", "measured", "unit"]),
                        json!({
                            "predicted": { "type": "number" },
                            "measured": { "type": "number" },
                            "unit": { "type": "string", "pattern": "\\S" },
                        })),
                ],
            },
        },
    })
}

fn name_pattern() -> String {
    format!("^[A-Za-z0-9_.-]{{1,{MAX_NAME_LEN}}}$")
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
            {"name": "completed", "kind": "flag", "value": true},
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
    fn a_run_measured_earlier_keeps_its_own_time() {
        let text = r#"{"measurement": "m", "recorded_at_ms": 1764433831000, "observations": []}"#;
        assert_eq!(
            run_data_from_json(text, 7).unwrap().recorded_at_ms,
            1_764_433_831_000
        );
        let null = r#"{"measurement": "m", "recorded_at_ms": null, "observations": []}"#;
        assert_eq!(run_data_from_json(null, 7).unwrap().recorded_at_ms, 7);
    }

    #[test]
    fn a_time_that_is_not_whole_milliseconds_since_1970_is_refused() {
        for time in ["-1", "1.5", "\"2026-11-29\"", "true", "1e30"] {
            let text =
                format!(r#"{{"measurement": "m", "recorded_at_ms": {time}, "observations": []}}"#);
            assert!(
                matches!(run_data_from_json(&text, 7), Err(JsonError::Malformed(_))),
                "{time}"
            );
        }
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
            Err(JsonError::UnknownKind {
                observation: "observations[0] ('x')".into(),
                kind: "video".into(),
            })
        );
    }

    #[test]
    fn an_unknown_direction_is_its_own_error() {
        let text = r#"{"measurement":"m","observations":[{"name":"x","kind":"number","value":1,"unit":"s","better":"up"}]}"#;
        assert_eq!(
            run_data_from_json(text, 0),
            Err(JsonError::UnknownDirection {
                observation: "observations[0] ('x')".into(),
                direction: "up".into(),
            })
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

#[cfg(test)]
mod schema_tests {
    use super::*;
    use ledgerbook_testkit::mutate::each_change;
    use serde_json::Value as Json;

    const RUN: &str = r#"{
        "measurement": "cold-load",
        "group": "devstral",
        "conditions": {"cache": "warm"},
        "observations": [
            {"name": "prompt_ms", "kind": "number", "value": 8944, "unit": "ms", "better": "lower"},
            {"name": "completed", "kind": "flag", "value": true},
            {"name": "answer", "kind": "text", "value": "ok"},
            {"name": "cold_ready", "kind": "predicted", "predicted": 2.0, "measured": 2.3, "unit": "s"}
        ]
    }"#;

    /// Whether a run is accepted: the parser reads it and the store's rules hold.
    fn accepted_by_parser(text: &str) -> bool {
        match run_data_from_json(text, 0) {
            Ok(data) => data.validate().is_ok(),
            Err(_) => false,
        }
    }

    fn accepted_by_schema(validator: &jsonschema::Validator, text: &str) -> bool {
        match serde_json::from_str::<Json>(text) {
            Ok(value) => validator.is_valid(&value),
            Err(_) => false,
        }
    }

    fn validator() -> jsonschema::Validator {
        jsonschema::validator_for(&input_schema()).expect("the input schema is valid")
    }

    #[test]
    fn the_example_run_is_accepted_by_both() {
        assert!(accepted_by_parser(RUN));
        assert!(accepted_by_schema(&validator(), RUN));
    }

    #[test]
    fn the_schema_lists_exactly_the_kinds_and_directions_the_parser_reads() {
        let schema = input_schema().to_string();
        for kind in KINDS {
            assert!(schema.contains(&format!("\"{kind}\"")), "{kind}");
        }
        for direction in DIRECTIONS {
            assert!(schema.contains(&format!("\"{direction}\"")), "{direction}");
        }
    }

    /// Every one-field change of the example (removed, replaced, or an extra field) must be accepted
    /// by both the schema and the parser, or refused by both.
    #[test]
    fn schema_and_parser_agree_on_every_one_field_change() {
        let validator = validator();
        let base: Json = serde_json::from_str(RUN).unwrap();
        let checked = each_change(&base, |value, path, how| {
            let text = value.to_string();
            let parser = accepted_by_parser(&text);
            let schema = validator.is_valid(value);
            assert_eq!(
                parser, schema,
                "{how} {path:?}: parser accepts {parser}, schema accepts {schema}: {text}"
            );
            Some(())
        });
        assert!(checked > 100, "only {checked} changes checked");
    }

    /// The parser must survive any prefix of a valid run and any byte-level corruption of it:
    /// it returns an answer, never panics. Deterministic, so a failure can be replayed.
    #[test]
    fn the_parser_survives_truncated_and_corrupted_input() {
        for end in 0..=RUN.len() {
            if RUN.is_char_boundary(end) {
                let _ = run_data_from_json(&RUN[..end], 0);
            }
        }
        let bytes = RUN.as_bytes();
        let noise = b"{}[]\":,\\0 \x00\xff-e.9truefalsenull";
        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        for _ in 0..5000 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let at = (state >> 33) as usize % bytes.len();
            let with = noise[(state >> 17) as usize % noise.len()];
            let mut corrupted = bytes.to_vec();
            corrupted[at] = with;
            if let Ok(text) = String::from_utf8(corrupted) {
                let _ = run_data_from_json(&text, 0);
            }
        }
    }
}
