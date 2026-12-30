//! Domain types: a run of a measurement, its observations and its conditions.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use crate::error::ValidationError;

/// The longest name a measurement, group, observation or condition key may have.
pub const MAX_NAME_LEN: usize = 128;

/// The reserved observation name that marks whether a run completed.
pub const COMPLETED: &str = "completed";

/// Which way a number is better.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// A smaller number is better, as for a time.
    LowerIsBetter,
    /// A larger number is better, as for a speed.
    HigherIsBetter,
    /// Neither is better: the number only describes.
    NoPreference,
}

impl Direction {
    /// Short name for diagnostics and formatting.
    pub fn name(self) -> &'static str {
        match self {
            Self::LowerIsBetter => "lower",
            Self::HigherIsBetter => "higher",
            Self::NoPreference => "none",
        }
    }
}

/// The kind of an observation. It follows from the value, so it is never stored separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A number with a unit.
    Number,
    /// Pass or fail.
    Flag,
    /// Free text.
    Text,
    /// A predicted and a measured number, with a unit.
    Predicted,
}

impl Kind {
    /// Short name for diagnostics and formatting.
    pub fn name(self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::Flag => "flag",
            Self::Text => "text",
            Self::Predicted => "predicted",
        }
    }
}

/// One value a run produced.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A number with a unit, and which way is better.
    Number {
        /// The number. It must be finite.
        value: f64,
        /// What the number counts, such as `ms`. It must not be blank.
        unit: String,
        /// Which way is better.
        better: Direction,
    },
    /// Pass (`true`) or fail (`false`).
    Flag(bool),
    /// Free text.
    Text(String),
    /// A prediction, and what was measured against it.
    Predicted {
        /// The number that was predicted. It must be finite.
        predicted: f64,
        /// The number that was measured. It must be finite.
        measured: f64,
        /// The unit of both numbers. It must not be blank.
        unit: String,
    },
}

impl Value {
    /// The kind of the value.
    pub fn kind(&self) -> Kind {
        match self {
            Value::Number { .. } => Kind::Number,
            Value::Flag(_) => Kind::Flag,
            Value::Text(_) => Kind::Text,
            Value::Predicted { .. } => Kind::Predicted,
        }
    }

    /// Approximate heap and inline size in bytes, used to enforce scan memory bounds.
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + match self {
                Value::Number { unit, .. } | Value::Predicted { unit, .. } => unit.len(),
                Value::Text(text) => text.len(),
                Value::Flag(_) => 0,
            }
    }
}

#[derive(Debug, Clone, PartialEq)]
/// One value a run produced, under a name.
pub struct Observation {
    /// The name of the observation, unique within its run.
    pub name: String,
    /// The value.
    pub value: Value,
}

impl Observation {
    /// Approximate size in bytes, used to enforce scan memory bounds.
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.name.len() + self.value.approx_bytes()
    }
}

/// Facts that can change a run's values, such as the machine or the cache state. Ordered by key.
pub type Conditions = BTreeMap<String, String>;

/// The conditions of a run from three layers. A later layer overrides an earlier one: the machine's
/// own, then the run's, then the caller's, such as the flags of a command. One rule, so every
/// program that records runs gives the same answer.
pub fn layer_conditions(
    mut machine: Conditions,
    from_run: Conditions,
    from_caller: Conditions,
) -> Conditions {
    machine.extend(from_run);
    machine.extend(from_caller);
    machine
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// The identity of a stored run, as the store gave it.
pub struct RunId(pub i64);

/// A run before it is stored.
#[derive(Debug, Clone, PartialEq)]
pub struct RunData {
    /// What was measured: a name.
    pub measurement: String,
    /// Runs that repeat one measurement under the same conditions share a group.
    pub group: Option<String>,
    /// When the run was recorded, in milliseconds since 1970.
    pub recorded_at_ms: i64,
    /// Facts that can change the values, such as the machine or the cache.
    pub conditions: Conditions,
    /// What the run produced. There is at least one.
    pub observations: Vec<Observation>,
    /// The input as it was given, kept so no information is lost when a kind is added.
    pub raw: Option<String>,
}

/// A stored run.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// The identity the store gave the run.
    pub id: RunId,
    /// The run itself.
    pub data: RunData,
}

impl Run {
    /// Whether this run failed: it carries the `completed` observation as `Value::Flag(false)`.
    pub fn is_failed(&self) -> bool {
        self.data.is_failed()
    }

    /// The group label used by summaries and reports: the explicit group name, or `"run <id>"`
    /// when the run has no group.
    pub fn group_key(&self) -> Cow<'_, str> {
        match &self.data.group {
            Some(group) => Cow::Borrowed(group.as_str()),
            None => Cow::Owned(format!("run {}", self.id.0)),
        }
    }

    /// Approximate size in bytes, used to enforce scan memory bounds.
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<RunId>() + self.data.approx_bytes()
    }
}

impl RunData {
    /// Approximate size in bytes, used to enforce scan memory bounds.
    pub fn approx_bytes(&self) -> usize {
        let conditions_bytes: usize = self
            .conditions
            .iter()
            .map(|(k, v)| k.len() + v.len() + 2 * std::mem::size_of::<String>())
            .sum();
        let observations_bytes: usize = self
            .observations
            .iter()
            .map(Observation::approx_bytes)
            .sum();
        std::mem::size_of::<Self>()
            + self.measurement.len()
            + self.group.as_ref().map_or(0, String::len)
            + conditions_bytes
            + observations_bytes
            + self.raw.as_ref().map_or(0, String::len)
    }

    /// Whether this run failed: it carries the `completed` observation as `Value::Flag(false)`.
    pub fn is_failed(&self) -> bool {
        self.observations
            .iter()
            .any(|o| o.name == COMPLETED && o.value == Value::Flag(false))
    }

    /// Checks names, values and conditions. A run that fails is never stored.
    pub fn validate(&self) -> Result<(), ValidationError> {
        check_field_name("measurement", &self.measurement)?;
        if let Some(group) = &self.group {
            check_field_name("group", group)?;
        }
        for key in self.conditions.keys() {
            check_field_name("condition", key)?;
        }
        if self.observations.is_empty() {
            return Err(ValidationError::NoObservations);
        }
        let mut seen = BTreeSet::new();
        for observation in &self.observations {
            check_field_name("observation", &observation.name)?;
            if !seen.insert(observation.name.as_str()) {
                return Err(ValidationError::DuplicateObservation(
                    observation.name.clone(),
                ));
            }
            check_value(&observation.name, &observation.value)?;
        }
        Ok(())
    }
}

/// A name is 1 to [`MAX_NAME_LEN`] characters: ASCII letters, digits, `_`, `-` and `.`.
pub fn check_name(name: &str) -> Result<(), ValidationError> {
    if is_valid_name(name) {
        Ok(())
    } else {
        Err(ValidationError::InvalidName(name.to_string()))
    }
}

fn check_field_name(field: &'static str, name: &str) -> Result<(), ValidationError> {
    if is_valid_name(name) {
        Ok(())
    } else {
        Err(ValidationError::InvalidFieldName {
            field,
            name: name.to_string(),
        })
    }
}

fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn check_value(name: &str, value: &Value) -> Result<(), ValidationError> {
    match value {
        Value::Number { value, unit, .. } => {
            check_finite(name, *value)?;
            check_unit(name, unit)
        }
        Value::Predicted {
            predicted,
            measured,
            unit,
        } => {
            check_finite(name, *predicted)?;
            check_finite(name, *measured)?;
            check_unit(name, unit)
        }
        Value::Flag(_) | Value::Text(_) => Ok(()),
    }
}

fn check_finite(name: &str, value: f64) -> Result<(), ValidationError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(ValidationError::NonFiniteNumber(name.to_string()))
    }
}

fn check_unit(name: &str, unit: &str) -> Result<(), ValidationError> {
    if unit.trim().is_empty() {
        Err(ValidationError::MissingUnit(name.to_string()))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conditions(pairs: &[(&str, &str)]) -> Conditions {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn a_later_layer_of_conditions_overrides_an_earlier_one() {
        let layered = layer_conditions(
            conditions(&[("os", "machine"), ("cache", "machine"), ("keep", "machine")]),
            conditions(&[("cache", "run"), ("engine", "run")]),
            conditions(&[("engine", "caller")]),
        );
        assert_eq!(
            layered,
            conditions(&[
                ("os", "machine"),
                ("cache", "run"),
                ("keep", "machine"),
                ("engine", "caller")
            ])
        );
    }

    fn number(name: &str, value: f64) -> Observation {
        Observation {
            name: name.into(),
            value: Value::Number {
                value,
                unit: "ms".into(),
                better: Direction::LowerIsBetter,
            },
        }
    }

    fn run_with(observations: Vec<Observation>) -> RunData {
        RunData {
            measurement: "cold-load".into(),
            group: None,
            recorded_at_ms: 0,
            conditions: Conditions::new(),
            observations,
            raw: None,
        }
    }

    #[test]
    fn a_well_formed_run_validates() {
        assert_eq!(run_with(vec![number("prompt_ms", 1.0)]).validate(), Ok(()));
    }

    #[test]
    fn names_are_checked() {
        assert!(check_name("devstral-q3ks").is_ok());
        assert!(check_name("qwen3.8_27b").is_ok());
        assert_eq!(
            check_name(""),
            Err(ValidationError::InvalidName(String::new()))
        );
        assert_eq!(
            check_name("has space"),
            Err(ValidationError::InvalidName("has space".into()))
        );
        assert!(check_name(&"x".repeat(MAX_NAME_LEN + 1)).is_err());
    }

    #[test]
    fn a_run_needs_an_observation() {
        assert_eq!(
            run_with(vec![]).validate(),
            Err(ValidationError::NoObservations)
        );
    }

    #[test]
    fn observation_names_are_unique_within_a_run() {
        let run = run_with(vec![number("a", 1.0), number("a", 2.0)]);
        assert_eq!(
            run.validate(),
            Err(ValidationError::DuplicateObservation("a".into()))
        );
    }

    #[test]
    fn numbers_must_be_finite_and_have_a_unit() {
        assert_eq!(
            run_with(vec![number("a", f64::NAN)]).validate(),
            Err(ValidationError::NonFiniteNumber("a".into()))
        );
        let no_unit = Observation {
            name: "a".into(),
            value: Value::Number {
                value: 1.0,
                unit: " ".into(),
                better: Direction::NoPreference,
            },
        };
        assert_eq!(
            run_with(vec![no_unit]).validate(),
            Err(ValidationError::MissingUnit("a".into()))
        );
    }

    #[test]
    fn kinds_follow_values() {
        assert_eq!(Value::Flag(true).kind(), Kind::Flag);
        assert_eq!(Value::Text("ok".into()).kind(), Kind::Text);
        assert_eq!(
            Value::Predicted {
                predicted: 1.0,
                measured: 2.0,
                unit: "s".into()
            }
            .kind(),
            Kind::Predicted
        );
    }
}
