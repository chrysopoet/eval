//! The store port: what the core needs from storage, and the one rule for recording.

use crate::domain::{Conditions, Run, RunData, RunId};
use crate::error::{RecordError, StoreError};

/// Storage for runs. Runs are never overwritten. Callers record through [`record`], which checks
/// the run first; `insert` stores what it is given.
pub trait RunStore {
    fn insert(&mut self, data: RunData) -> Result<RunId, StoreError>;
    fn get(&self, id: RunId) -> Result<Run, StoreError>;
    fn list(&self, filter: &Filter) -> Result<Vec<Run>, StoreError>;
}

/// Which runs to list. Each set field must match; an unset field matches everything.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filter {
    pub measurement: Option<String>,
    pub group: Option<String>,
    /// Every pair must be present in the run's conditions with the same value.
    pub conditions: Conditions,
}

impl Filter {
    pub fn matches(&self, run: &Run) -> bool {
        self.measurement
            .as_ref()
            .is_none_or(|m| *m == run.data.measurement)
            && self
                .group
                .as_ref()
                .is_none_or(|g| run.data.group.as_ref() == Some(g))
            && self
                .conditions
                .iter()
                .all(|(key, value)| run.data.conditions.get(key) == Some(value))
    }
}

/// Checks a run and stores it.
pub fn record<S: RunStore + ?Sized>(store: &mut S, data: RunData) -> Result<RunId, RecordError> {
    data.validate()?;
    Ok(store.insert(data)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Direction, Observation, Value};
    use crate::error::ValidationError;

    struct Refusing;

    impl RunStore for Refusing {
        fn insert(&mut self, _: RunData) -> Result<RunId, StoreError> {
            Err(StoreError::Unreachable("disk full".into()))
        }
        fn get(&self, id: RunId) -> Result<Run, StoreError> {
            Err(StoreError::NotFound(id))
        }
        fn list(&self, _: &Filter) -> Result<Vec<Run>, StoreError> {
            Ok(vec![])
        }
    }

    fn valid() -> RunData {
        RunData {
            measurement: "m".into(),
            group: None,
            recorded_at_ms: 0,
            conditions: Conditions::new(),
            observations: vec![Observation {
                name: "x".into(),
                value: Value::Number {
                    value: 1.0,
                    unit: "s".into(),
                    better: Direction::NoPreference,
                },
            }],
            raw: None,
        }
    }

    #[test]
    fn record_refuses_an_invalid_run_without_calling_the_store() {
        let mut invalid = valid();
        invalid.observations.clear();
        let result = record(&mut Refusing, invalid);
        assert_eq!(
            result,
            Err(RecordError::Invalid(ValidationError::NoObservations))
        );
    }

    #[test]
    fn record_passes_store_failures_on() {
        let result = record(&mut Refusing, valid());
        assert_eq!(
            result,
            Err(RecordError::Store(StoreError::Unreachable(
                "disk full".into()
            )))
        );
    }
}
