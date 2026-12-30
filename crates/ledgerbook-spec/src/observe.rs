//! `[[observe]]` entry types, validation, and JSON Pointer extraction (ADR dz8c).

use std::fmt;

use ledgerbook::domain::{check_name, Direction, Observation, Value as Observed};
use serde_json::Value as Json;

use crate::raw::{RawBetter, RawKind, RawObserve};
use crate::template::is_pointer;
use crate::{PredictionSpec, Spec, SpecError};

/// The kind of value an `[[observe]]` entry reads, and how it is recorded (ADR dz8c).
#[derive(Debug, Clone, PartialEq)]
pub enum ObserveKind {
    /// A JSON number, recorded as a number in this unit, with this direction.
    Number {
        /// The unit of the number. Not blank.
        unit: String,
        /// Which way the number is better.
        better: Direction,
    },
    /// `true` or `false`, recorded as a flag.
    Flag,
    /// A JSON string, recorded as text.
    Text,
}

impl ObserveKind {
    /// The kind's name, as a spec writes it: `number`, `flag` or `text`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Number { .. } => "number",
            Self::Flag => "flag",
            Self::Text => "text",
        }
    }
}

/// An `[[observe]]` entry: one value of the command's JSON output, recorded as one observation
/// (ADR dz8c).
#[derive(Debug, Clone, PartialEq)]
pub struct ObserveSpec {
    /// The name of the recorded observation.
    pub name: String,
    /// A JSON Pointer (RFC 6901) into the command's standard output. Literal: no placeholders.
    pub pointer: String,
    /// What the pointer must find, and how it is recorded.
    pub kind: ObserveKind,
    /// The value the pointer must find for the run to pass (ADR dz8c). Of the entry's kind. Absent
    /// when any value of the kind passes.
    pub equals: Option<Json>,
}

/// The type of a JSON value, as an [`ObserveError`] names what a pointer found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonKind {
    /// `null`.
    Null,
    /// `true` or `false`.
    Flag,
    /// A number.
    Number,
    /// A string.
    Text,
    /// An array.
    Array,
    /// An object.
    Object,
}

impl JsonKind {
    fn of(value: &Json) -> JsonKind {
        match value {
            Json::Null => Self::Null,
            Json::Bool(_) => Self::Flag,
            Json::Number(_) => Self::Number,
            Json::String(_) => Self::Text,
            Json::Array(_) => Self::Array,
            Json::Object(_) => Self::Object,
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Flag => "a flag",
            Self::Number => "a number",
            Self::Text => "a string",
            Self::Array => "an array",
            Self::Object => "an object",
        }
    }
}

/// An `[[observe]]` entry whose pointer found nothing, or a value of another kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    /// The entry's name.
    pub name: String,
    /// The entry's pointer.
    pub pointer: String,
    /// The kind the entry reads: `number`, `flag` or `text`.
    pub wanted: &'static str,
    /// What the pointer found: `None` when it found nothing.
    pub found: Option<JsonKind>,
}

/// Why a command's output did not give every value its spec's `[[observe]]` entries name. A run
/// whose output gives this does not pass (ADR dz8c).
#[derive(Debug, Clone, PartialEq)]
pub enum ObserveError {
    /// The output is not a JSON document. The detail is the JSON reader's, for people.
    NotJson(String),
    /// Each entry whose pointer found nothing or a value of another kind, in the spec's order.
    Unread(Vec<Unread>),
    /// Each entry whose pointer found a value of its kind that is not the `equals` value it names
    /// (ADR dz8c), in the spec's order.
    Mismatch(Vec<Mismatch>),
}

/// An `[[observe]]` entry whose pointer found a value other than its `equals` value (ADR dz8c).
#[derive(Debug, Clone, PartialEq)]
pub struct Mismatch {
    /// The entry's name.
    pub name: String,
    /// The entry's pointer.
    pub pointer: String,
    /// The value the entry names.
    pub expected: Json,
    /// The value the pointer found.
    pub found: Json,
}

impl fmt::Display for ObserveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotJson(detail) => write!(f, "its output is not JSON: {detail}"),
            Self::Unread(unread) => {
                let each: Vec<String> = unread
                    .iter()
                    .map(|u| match u.found {
                        None => format!(
                            "'{}' found nothing where observe '{}' reads a {}",
                            u.pointer, u.name, u.wanted
                        ),
                        Some(found) => format!(
                            "'{}' found {} where observe '{}' reads a {}",
                            u.pointer,
                            found.describe(),
                            u.name,
                            u.wanted
                        ),
                    })
                    .collect();
                write!(f, "its output: {}", each.join("; "))
            }
            Self::Mismatch(mismatches) => {
                let each: Vec<String> = mismatches
                    .iter()
                    .map(|m| {
                        format!(
                            "'{}' is {} where observe '{}' must be {}",
                            m.pointer, m.found, m.name, m.expected
                        )
                    })
                    .collect();
                write!(f, "its output: {}", each.join("; "))
            }
        }
    }
}

impl std::error::Error for ObserveError {}

impl Spec {
    /// Reads the values the spec's `[[observe]]` entries name from a command's standard output, a
    /// JSON document, as one observation each, in the spec's order (ADR dz8c). Every pointer must
    /// find a value of its entry's kind; the error names each one that does not.
    pub fn read_observations(&self, stdout: &[u8]) -> Result<Vec<Observation>, ObserveError> {
        if stdout.iter().all(|b| b.is_ascii_whitespace()) {
            return Err(ObserveError::NotJson(
                "standard output was empty (expected JSON)".to_string(),
            ));
        }
        let output: Json = serde_json::from_slice(stdout)
            .map_err(|error| ObserveError::NotJson(error.to_string()))?;
        let mut observations = Vec::new();
        let mut unread = Vec::new();
        let mut mismatches = Vec::new();
        for entry in &self.observe {
            let found = output.pointer(&entry.pointer);
            if let (Some(expected), Some(found)) = (&entry.equals, found) {
                if !same_value(found, expected) && kind_matches(&entry.kind, found) {
                    mismatches.push(Mismatch {
                        name: entry.name.clone(),
                        pointer: entry.pointer.clone(),
                        expected: expected.clone(),
                        found: found.clone(),
                    });
                    continue;
                }
            }
            let value = match (&entry.kind, found) {
                (ObserveKind::Number { unit, better }, Some(Json::Number(number))) => {
                    number.as_f64().map(|value| Observed::Number {
                        value,
                        unit: unit.clone(),
                        better: *better,
                    })
                }
                (ObserveKind::Flag, Some(Json::Bool(flag))) => Some(Observed::Flag(*flag)),
                (ObserveKind::Text, Some(Json::String(text))) => Some(Observed::Text(text.clone())),
                _ => None,
            };
            match value {
                Some(value) => observations.push(Observation {
                    name: entry.name.clone(),
                    value,
                }),
                None => unread.push(Unread {
                    name: entry.name.clone(),
                    pointer: entry.pointer.clone(),
                    wanted: entry.kind.name(),
                    found: found.map(JsonKind::of),
                }),
            }
        }
        if !unread.is_empty() {
            return Err(ObserveError::Unread(unread));
        }
        if !mismatches.is_empty() {
            return Err(ObserveError::Mismatch(mismatches));
        }
        Ok(observations)
    }
}

/// The `[[observe]]` tables, each checked, and checked against each other and the predictions. That
/// a name is not one the runner records is checked by the runner, which owns that table.
pub(crate) fn observe_entries(
    raw: Vec<RawObserve>,
    predictions: &[PredictionSpec],
    errors: &mut Vec<SpecError>,
) -> Vec<ObserveSpec> {
    let mut checked: Vec<ObserveSpec> = Vec::new();
    for (index, entry) in raw.into_iter().enumerate() {
        let name = &entry.name;
        let path = format!("observe[{index}] ('{name}')");
        let mut entry_ok = true;
        if let Err(e) = check_name(name) {
            errors.push(SpecError::Invalid(format!("observe[{index}].name: {e}")));
            entry_ok = false;
        }
        if checked.iter().any(|other| other.name == *name) {
            errors.push(SpecError::Invalid(format!(
                "observe[{index}].name: observe name '{name}' is used twice"
            )));
            entry_ok = false;
        }
        if predictions.iter().any(|p| p.name == *name) {
            errors.push(SpecError::Invalid(format!(
                "observe[{index}].name: observe name '{name}' is also the name of a prediction"
            )));
            entry_ok = false;
        }
        if !is_pointer(&entry.pointer) {
            errors.push(SpecError::Invalid(format!(
                "{path}.pointer: '{}' must be a JSON Pointer, such as \"/memory/peak\"",
                entry.pointer
            )));
            entry_ok = false;
        }
        let kind = match (entry.kind, entry.unit, entry.better) {
            (RawKind::Number, None, _) => {
                errors.push(SpecError::Invalid(format!(
                    "{path}.unit: a number needs a unit, such as unit = \"ms\""
                )));
                entry_ok = false;
                None
            }
            (RawKind::Number, Some(unit), _) if unit.trim().is_empty() => {
                errors.push(SpecError::Invalid(format!(
                    "{path}.unit: unit must not be blank"
                )));
                entry_ok = false;
                None
            }
            (RawKind::Number, Some(unit), better) => Some(ObserveKind::Number {
                unit,
                better: match better {
                    Some(RawBetter::Lower) => Direction::LowerIsBetter,
                    Some(RawBetter::Higher) => Direction::HigherIsBetter,
                    Some(RawBetter::None) | None => Direction::NoPreference,
                },
            }),
            (RawKind::Flag | RawKind::Text, Some(_), _)
            | (RawKind::Flag | RawKind::Text, _, Some(_)) => {
                errors.push(SpecError::Invalid(format!(
                    "{path}: unit and better are for a number; a flag or text has neither"
                )));
                entry_ok = false;
                None
            }
            (RawKind::Flag, None, None) => Some(ObserveKind::Flag),
            (RawKind::Text, None, None) => Some(ObserveKind::Text),
        };
        let Some(kind) = kind else {
            continue;
        };
        let equals = match (&entry.equals, &kind) {
            (None, _) => None,
            (Some(Json::Number(_)), ObserveKind::Number { .. })
            | (Some(Json::Bool(_)), ObserveKind::Flag)
            | (Some(Json::String(_)), ObserveKind::Text) => entry.equals.clone(),
            (Some(_), _) => {
                errors.push(SpecError::Invalid(format!(
                    "{path}.equals: equals must be a {}, as the kind says",
                    match kind {
                        ObserveKind::Number { .. } => "number",
                        ObserveKind::Flag => "true or false",
                        ObserveKind::Text => "string",
                    }
                )));
                entry_ok = false;
                None
            }
        };
        if entry_ok {
            checked.push(ObserveSpec {
                name: entry.name,
                pointer: entry.pointer,
                kind,
                equals,
            });
        }
    }
    checked
}

/// Whether a JSON value is of an observe entry's kind. A number is compared as a number, so `0`
/// and `0.0` are the same value (ADR dz8c).
fn kind_matches(kind: &ObserveKind, value: &Json) -> bool {
    matches!(
        (kind, value),
        (ObserveKind::Number { .. }, Json::Number(_))
            | (ObserveKind::Flag, Json::Bool(_))
            | (ObserveKind::Text, Json::String(_))
    )
}

/// Whether two JSON values are the same, with numbers compared as numbers (ADR dz8c).
fn same_value(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}
