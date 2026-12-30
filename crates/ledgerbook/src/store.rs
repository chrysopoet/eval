//! The store port: what the core needs from storage, and the one rule for recording.

use std::collections::{BTreeMap, BTreeSet};

use crate::domain::{Conditions, Run, RunData, RunId};
use crate::error::{RecordError, StoreError};

/// Read-only access to stored runs. Implemented by both read-only inspection handles and full
/// writable [`RunStore`] implementations.
pub trait ReadStore {
    /// The run with this id, or `NotFound`.
    fn get(&self, id: RunId) -> Result<Run, StoreError>;
    /// The runs that match the filter, oldest first. With a `limit`, the newest that match.
    fn list(&self, filter: &Filter) -> Result<Vec<Run>, StoreError>;
    /// The tags of the run with this id, in order.
    fn tags_of(&self, id: RunId) -> Result<BTreeSet<String>, StoreError>;
    /// The tags of each run in `ids`, keyed by run id. Missing ids are omitted unless the caller
    /// checks existence separately; runs without tags may be omitted from the map.
    fn tags_of_many(&self, ids: &[RunId]) -> Result<BTreeMap<RunId, BTreeSet<String>>, StoreError> {
        let mut all = BTreeMap::new();
        for &id in ids {
            let tags = self.tags_of(id)?;
            if !tags.is_empty() {
                all.insert(id, tags);
            }
        }
        Ok(all)
    }
    /// The batch id of the newest matching run (by `recorded_at_ms`, then `id`) that carries a
    /// `batch` condition, or `None` if no matching run has one.
    fn latest_batch(&self, filter: &Filter) -> Result<Option<String>, StoreError> {
        let mut newest: Option<((i64, RunId), String)> = None;
        self.scan(filter, &mut |run| {
            if let Some(batch) = run.data.conditions.get(crate::workflow::BATCH) {
                let at = (run.data.recorded_at_ms, run.id);
                if newest.as_ref().is_none_or(|(best, _)| at > *best) {
                    newest = Some((at, batch.clone()));
                }
            }
        })?;
        Ok(newest.map(|(_, batch)| batch))
    }
    /// Calls `visit` with each run that matches the filter, oldest first, as [`ReadStore::list`]
    /// would give them, its limit included. A store that can read one run at a time does, so a
    /// caller that keeps less than the runs reads a large store in little memory (ADR yufv). The
    /// default reads `list`.
    fn scan(&self, filter: &Filter, visit: &mut dyn FnMut(&Run)) -> Result<(), StoreError> {
        for run in self.list(filter)? {
            visit(&run);
        }
        Ok(())
    }
}

/// Storage for runs. Runs are never overwritten. Callers record through [`record`], which checks
/// the run first; `insert` stores what it is given. A run may be removed, and tagged, by an explicit
/// request (ADR yufv); its tags are kept apart from it, so a run itself never changes.
pub trait RunStore: ReadStore {
    /// Stores a run and returns the identity the store gave it. A stored run is never replaced.
    fn insert(&mut self, data: RunData) -> Result<RunId, StoreError>;
    /// Removes the runs with these ids, and their tags, and says how many there were. An id that is
    /// not there is `NotFound`, and nothing is removed.
    fn delete(&mut self, ids: &[RunId]) -> Result<usize, StoreError>;
    /// Puts `tag` on the runs with these ids, and says on how many it was not there before. An id
    /// that is not there is `NotFound`, and nothing is tagged.
    fn tag(&mut self, ids: &[RunId], tag: &str) -> Result<usize, StoreError>;
    /// Takes `tag` off the runs with these ids, and says from how many it was taken.
    fn untag(&mut self, ids: &[RunId], tag: &str) -> Result<usize, StoreError>;
}

/// Which runs to list. Each set field must match; an unset field matches everything.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filter {
    /// Only runs of this measurement.
    pub measurement: Option<String>,
    /// Only runs in this group.
    pub group: Option<String>,
    /// Every pair must be present in the run's conditions with the same value.
    pub conditions: Conditions,
    /// At most this many runs: the newest that match, still listed oldest first. A store reads no
    /// more than it returns, so a limit bounds the memory a listing uses.
    pub limit: Option<usize>,
    /// Runs that carry any of these tags are left out (ADR yufv). The store applies it, since a
    /// run's tags are kept apart from it.
    pub without_tags: Vec<String>,
}

impl Filter {
    /// Whether a run satisfies the filter. The limit is not part of it: the store applies that.
    pub fn matches(&self, run: &Run) -> bool {
        self.measurement
            .as_ref()
            .is_none_or(|m| *m == run.data.measurement)
            && self
                .group
                .as_ref()
                .is_none_or(|g| run.data.group.as_ref() == Some(g))
            && self.matches_conditions(&run.data.conditions)
    }

    /// Check condition pairs before a store decodes the observations.
    pub fn matches_conditions(&self, conditions: &Conditions) -> bool {
        self.conditions
            .iter()
            .all(|(key, value)| conditions.get(key) == Some(value))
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

    impl ReadStore for Refusing {
        fn get(&self, id: RunId) -> Result<Run, StoreError> {
            Err(StoreError::NotFound(id))
        }
        fn list(&self, _: &Filter) -> Result<Vec<Run>, StoreError> {
            Ok(vec![])
        }
        fn tags_of(&self, _: RunId) -> Result<BTreeSet<String>, StoreError> {
            Ok(BTreeSet::new())
        }
    }

    impl RunStore for Refusing {
        fn insert(&mut self, _: RunData) -> Result<RunId, StoreError> {
            Err(StoreError::Unreachable("disk full".into()))
        }
        fn delete(&mut self, _: &[RunId]) -> Result<usize, StoreError> {
            Ok(0)
        }
        fn tag(&mut self, _: &[RunId], _: &str) -> Result<usize, StoreError> {
            Ok(0)
        }
        fn untag(&mut self, _: &[RunId], _: &str) -> Result<usize, StoreError> {
            Ok(0)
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
