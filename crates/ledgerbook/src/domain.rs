//! Domain types: a run of a measurement, its observations and its conditions.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::ValidationError;

/// The longest name a measurement, group, observation or condition key may have.
pub const MAX_NAME_LEN: usize = 128;

/// Which way a number is better.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    LowerIsBetter,
    HigherIsBetter,
    NoPreference,
}

/// The kind of an observation. It follows from the value, so it is never stored separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Number,
    Flag,
    Text,
    Predicted,
}

/// One value a run produced.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Number {
        value: f64,
        unit: String,
        better: Direction,
    },
    Flag(bool),
    Text(String),
    Predicted {
        predicted: f64,
        measured: f64,
        unit: String,
    },
}

impl Value {
    pub fn kind(&self) -> Kind {
        match self {
            Value::Number { .. } => Kind::Number,
            Value::Flag(_) => Kind::Flag,
            Value::Text(_) => Kind::Text,
            Value::Predicted { .. } => Kind::Predicted,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Observation {
    pub name: String,
    pub value: Value,
}

/// Facts that can change a run's values, such as the machine or the cache state. Ordered by key.
pub type Conditions = BTreeMap<String, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunId(pub i64);

/// A run before it is stored.
#[derive(Debug, Clone, PartialEq)]
pub struct RunData {
    pub measurement: String,
    /// Runs that repeat one measurement under the same conditions share a group.
    pub group: Option<String>,
    pub recorded_at_ms: i64,
    pub conditions: Conditions,
    pub observations: Vec<Observation>,
    /// The input as it was given, kept so no information is lost when a kind is added.
    pub raw: Option<String>,
}

/// A stored run.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub id: RunId,
    pub data: RunData,
}

impl RunData {
    /// Checks names, values and conditions. A run that fails is never stored.
    pub fn validate(&self) -> Result<(), ValidationError> {
        check_name(&self.measurement)?;
        if let Some(group) = &self.group {
            check_name(group)?;
        }
        for key in self.conditions.keys() {
            check_name(key)?;
        }
        if self.observations.is_empty() {
            return Err(ValidationError::NoObservations);
        }
        let mut seen = BTreeSet::new();
        for observation in &self.observations {
            check_name(&observation.name)?;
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
    let well_formed = !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if well_formed {
        Ok(())
    } else {
        Err(ValidationError::InvalidName(name.to_string()))
    }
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
