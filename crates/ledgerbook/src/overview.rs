//! What a store holds (ADR yufv): its measurements, with their runs, groups, batches and
//! observations, and the check that a name a caller gave is one of them.

use std::collections::{BTreeMap, BTreeSet};

use crate::domain::{Direction, Kind, Run, RunId, Value};
use crate::error::{LookupError, StoreError};
use crate::store::{Filter, ReadStore, ScanLimits, ScanStats};
use crate::workflow::BATCH;

/// A batch within the filtered measurement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchOverview {
    /// Identifier accepted by `--batch`.
    pub id: String,
    /// First matching record in UTC milliseconds.
    pub first_recorded_ms: i64,
    /// Number of matching runs.
    pub runs: usize,
}

/// One measurement of a store, as the runs that match a filter show it.
#[derive(Debug, Clone, PartialEq)]
pub struct MeasurementOverview {
    /// The measurement's name.
    pub measurement: String,
    /// How many runs it has.
    pub runs: usize,
    /// When its first run was recorded, in milliseconds since 1970 (UTC).
    pub first_recorded_ms: i64,
    /// When its last run was recorded, in milliseconds since 1970 (UTC).
    pub last_recorded_ms: i64,
    /// Its groups, sorted. A run with no group is not in a group, as `summary` says `run N`.
    pub groups: Vec<String>,
    /// How many batches its runs belong to.
    pub batches: usize,
    /// Matching batches in ID order, excluding unbatched runs.
    pub batch_details: Vec<BatchOverview>,
    /// The batch `--batch last` selects: that of its newest run with a batch.
    pub last_batch: Option<String>,
    /// Its observations, in the order they first appear. A name recorded as two kinds, or with two
    /// units or directions, is listed once for each, so a mix shows.
    pub observations: Vec<ObservationOverview>,
}

/// One observation of a measurement, with one kind, unit and direction.
#[derive(Debug, Clone, PartialEq)]
pub struct ObservationOverview {
    /// The observation's name.
    pub name: String,
    /// Its kind.
    pub kind: Kind,
    /// Its unit, for a number or a prediction.
    pub unit: Option<String>,
    /// Which way is better, for a number.
    pub better: Option<Direction>,
    /// How many runs carry it with this kind, unit and direction.
    pub runs: usize,
}

/// What the runs that match `filter` hold, one entry per measurement, sorted by name. The runs are
/// read one at a time ([`ReadStore::scan`]), so the memory held is the overview's.
pub fn describe<S: ReadStore + ?Sized>(
    store: &S,
    filter: &Filter,
) -> Result<Vec<MeasurementOverview>, StoreError> {
    let (overviews, _) = describe_with_stats(store, filter, ScanLimits::default())?;
    Ok(overviews)
}

/// Like [`describe`], while enforcing `limits` (row and retained-memory guardrails) and returning
/// [`ScanStats`].
pub fn describe_with_stats<S: ReadStore + ?Sized>(
    store: &S,
    filter: &Filter,
    limits: ScanLimits,
) -> Result<(Vec<MeasurementOverview>, ScanStats), StoreError> {
    let mut found: BTreeMap<String, Building> = BTreeMap::new();
    let mut retained_bytes = 0usize;
    let stats = store.scan_with_stats(filter, limits, &mut |run| {
        let delta = if let Some(building) = found.get_mut(&run.data.measurement) {
            building.add(run)
        } else {
            let mut building = Building::new(run);
            let added = std::mem::size_of::<String>()
                + run.data.measurement.len()
                + std::mem::size_of::<Building>()
                + building.add(run);
            found.insert(run.data.measurement.clone(), building);
            added
        };
        retained_bytes = retained_bytes.saturating_add(delta);
        limits.check_memory(retained_bytes)
    })?;
    let overviews = found
        .into_iter()
        .map(|(measurement, building)| building.finish(measurement))
        .collect();
    Ok((overviews, stats))
}

/// Checks that `measurement`, and `observation` when given, are names the store holds: a run of the
/// whole store has the measurement, and a run of the measurement has the observation. A caller asks
/// when an answer came back empty, to tell a wrong name from filters that left no run.
pub fn check_names<S: ReadStore + ?Sized>(
    store: &S,
    measurement: &str,
    observation: Option<&str>,
) -> Result<(), LookupError> {
    let scoped = describe(
        store,
        &Filter {
            measurement: Some(measurement.to_string()),
            ..Filter::default()
        },
    )?;
    let Some(found) = scoped.iter().find(|m| m.measurement == measurement) else {
        let all = describe(store, &Filter::default())?;
        return Err(LookupError::UnknownMeasurement {
            name: measurement.to_string(),
            known: all.iter().map(|m| m.measurement.clone()).collect(),
        });
    };
    if let Some(observation) = observation {
        if !found.observations.iter().any(|o| o.name == observation) {
            let known: BTreeSet<String> =
                found.observations.iter().map(|o| o.name.clone()).collect();
            return Err(LookupError::UnknownObservation {
                measurement: measurement.to_string(),
                name: observation.to_string(),
                known: known.into_iter().collect(),
            });
        }
    }
    Ok(())
}

/// An overview while its runs are read.
struct Building {
    runs: usize,
    first: i64,
    last: i64,
    groups: BTreeSet<String>,
    batches: BTreeMap<String, BatchOverview>,
    newest_batch: Option<((i64, RunId), String)>,
    observations: Vec<ObservationOverview>,
}

impl Building {
    fn new(run: &Run) -> Self {
        Self {
            runs: 0,
            first: run.data.recorded_at_ms,
            last: run.data.recorded_at_ms,
            groups: BTreeSet::new(),
            batches: BTreeMap::new(),
            newest_batch: None,
            observations: Vec::new(),
        }
    }

    fn add(&mut self, run: &Run) -> usize {
        let mut added = 0usize;
        let data = &run.data;
        self.runs += 1;
        self.first = self.first.min(data.recorded_at_ms);
        self.last = self.last.max(data.recorded_at_ms);
        if let Some(group) = &data.group {
            if !self.groups.contains(group) {
                added += std::mem::size_of::<String>() + group.len();
                self.groups.insert(group.clone());
            }
        }
        if let Some(batch) = data.conditions.get(BATCH) {
            let entry = if let Some(entry) = self.batches.get_mut(batch) {
                entry
            } else {
                added += std::mem::size_of::<String>()
                    + batch.len() * 2
                    + std::mem::size_of::<BatchOverview>();
                self.batches
                    .entry(batch.clone())
                    .or_insert_with(|| BatchOverview {
                        id: batch.clone(),
                        first_recorded_ms: data.recorded_at_ms,
                        runs: 0,
                    })
            };
            entry.runs += 1;
            entry.first_recorded_ms = entry.first_recorded_ms.min(data.recorded_at_ms);
            // The rule of `latest_batch`: the newest by time, then by id.
            let at = (data.recorded_at_ms, run.id);
            match &mut self.newest_batch {
                Some((newest, name)) if at > *newest => {
                    *newest = at;
                    if name != batch {
                        name.clone_from(batch);
                    }
                }
                None => self.newest_batch = Some((at, batch.clone())),
                _ => {}
            }
        }
        for observation in &data.observations {
            let (unit, better) = match &observation.value {
                Value::Number { unit, better, .. } => (Some(unit.as_str()), Some(*better)),
                Value::Predicted { unit, .. } => (Some(unit.as_str()), None),
                Value::Flag(_) | Value::Text(_) => (None, None),
            };
            let kind = observation.value.kind();
            match self.observations.iter_mut().find(|o| {
                o.name == observation.name
                    && o.kind == kind
                    && o.unit.as_deref() == unit
                    && o.better == better
            }) {
                Some(known) => known.runs += 1,
                None => {
                    added += std::mem::size_of::<ObservationOverview>()
                        + observation.name.len()
                        + unit.map_or(0, str::len);
                    self.observations.push(ObservationOverview {
                        name: observation.name.clone(),
                        kind,
                        unit: unit.map(str::to_owned),
                        better,
                        runs: 1,
                    });
                }
            }
        }
        added
    }

    fn finish(self, measurement: String) -> MeasurementOverview {
        MeasurementOverview {
            measurement,
            runs: self.runs,
            first_recorded_ms: self.first,
            last_recorded_ms: self.last,
            groups: self.groups.into_iter().collect(),
            batches: self.batches.len(),
            batch_details: self.batches.into_values().collect(),
            last_batch: self.newest_batch.map(|(_, batch)| batch),
            observations: self.observations,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Conditions, Observation, RunData};
    use crate::workflow::latest_batch;

    /// A store of runs held in a list; `list` applies the filter, without tags or a limit.
    struct Runs(Vec<Run>);

    impl ReadStore for Runs {
        fn get(&self, id: RunId) -> Result<Run, StoreError> {
            Err(StoreError::NotFound(id))
        }
        fn list(&self, filter: &Filter) -> Result<Vec<Run>, StoreError> {
            Ok(self
                .0
                .iter()
                .filter(|r| filter.matches(r))
                .cloned()
                .collect())
        }
        fn tags_of(&self, _: RunId) -> Result<BTreeSet<String>, StoreError> {
            Ok(BTreeSet::new())
        }
    }

    fn run(id: i64, measurement: &str, group: Option<&str>, at: i64, batch: Option<&str>) -> Run {
        let mut conditions = Conditions::new();
        if let Some(batch) = batch {
            conditions.insert(BATCH.into(), batch.into());
        }
        Run {
            id: RunId(id),
            data: RunData {
                measurement: measurement.into(),
                group: group.map(Into::into),
                recorded_at_ms: at,
                conditions,
                observations: vec![
                    Observation {
                        name: "wall_time".into(),
                        value: Value::Number {
                            value: 1.0,
                            unit: "ms".into(),
                            better: Direction::LowerIsBetter,
                        },
                    },
                    Observation {
                        name: "completed".into(),
                        value: Value::Flag(true),
                    },
                ],
                raw: None,
            },
        }
    }

    fn store() -> Runs {
        let mut mixed = run(4, "load", Some("b"), 40, Some("x2"));
        mixed.data.observations[0].value = Value::Number {
            value: 1.0,
            unit: "s".into(),
            better: Direction::LowerIsBetter,
        };
        Runs(vec![
            run(1, "load", Some("a"), 10, Some("x1")),
            run(2, "load", Some("b"), 30, Some("x2")),
            // Recorded with an earlier time, but given a larger id: time decides first.
            run(3, "load", None, 20, Some("x3")),
            mixed,
            run(5, "other", Some("a"), 5, None),
        ])
    }

    #[test]
    fn an_overview_counts_runs_groups_batches_and_observations_by_measurement() {
        let store = store();
        let all = describe(&store, &Filter::default()).unwrap();
        assert_eq!(
            all.iter()
                .map(|m| m.measurement.as_str())
                .collect::<Vec<_>>(),
            ["load", "other"]
        );
        let load = &all[0];
        assert_eq!(load.runs, 4);
        assert_eq!((load.first_recorded_ms, load.last_recorded_ms), (10, 40));
        assert_eq!(load.groups, ["a", "b"]);
        assert_eq!(load.batches, 3);
        assert_eq!(load.batch_details[1].id, "x2");
        assert_eq!(load.batch_details[1].first_recorded_ms, 30);
        assert_eq!(load.batch_details[1].runs, 2);
        assert!(all[1].batch_details.is_empty());
        assert_eq!(load.last_batch.as_deref(), Some("x2"));
        let names: Vec<(&str, Option<&str>, usize)> = load
            .observations
            .iter()
            .map(|o| (o.name.as_str(), o.unit.as_deref(), o.runs))
            .collect();
        assert_eq!(
            names,
            [
                ("wall_time", Some("ms"), 3),
                ("completed", None, 4),
                ("wall_time", Some("s"), 1)
            ],
            "a name with two units is listed once for each"
        );
        assert_eq!(all[1].last_batch, None);
        assert_eq!(all[1].batches, 0);
    }

    #[test]
    fn the_last_batch_of_an_overview_is_the_one_latest_batch_gives() {
        let store = store();
        let load = Filter {
            measurement: Some("load".into()),
            ..Filter::default()
        };
        let runs = store.list(&load).unwrap();
        assert_eq!(
            describe(&store, &load).unwrap()[0].last_batch,
            latest_batch(&runs)
        );
    }

    #[test]
    fn an_overview_reads_only_the_runs_that_match() {
        let store = store();
        let only_a = Filter {
            group: Some("a".into()),
            ..Filter::default()
        };
        let all = describe(&store, &only_a).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].runs, 1);
        assert!(describe(&Runs(vec![]), &Filter::default())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_wrong_name_is_refused_with_the_names_that_exist() {
        let store = store();
        assert_eq!(check_names(&store, "load", Some("wall_time")), Ok(()));
        assert_eq!(check_names(&store, "load", None), Ok(()));
        assert_eq!(
            check_names(&store, "lod", Some("wall_time")),
            Err(LookupError::UnknownMeasurement {
                name: "lod".into(),
                known: vec!["load".into(), "other".into()],
            })
        );
        assert_eq!(
            check_names(&store, "load", Some("wal_time")),
            Err(LookupError::UnknownObservation {
                measurement: "load".into(),
                name: "wal_time".into(),
                known: vec!["completed".into(), "wall_time".into()],
            })
        );
    }

    #[test]
    fn check_names_scopes_to_target_measurement_before_falling_back() {
        use std::cell::RefCell;

        struct RecordingStore {
            inner: Runs,
            filters: RefCell<Vec<Option<String>>>,
        }

        impl ReadStore for RecordingStore {
            fn get(&self, id: RunId) -> Result<Run, StoreError> {
                self.inner.get(id)
            }
            fn list(&self, filter: &Filter) -> Result<Vec<Run>, StoreError> {
                self.filters.borrow_mut().push(filter.measurement.clone());
                self.inner.list(filter)
            }
            fn tags_of(&self, id: RunId) -> Result<BTreeSet<String>, StoreError> {
                self.inner.tags_of(id)
            }
        }

        let store = RecordingStore {
            inner: store(),
            filters: RefCell::new(Vec::new()),
        };
        assert_eq!(check_names(&store, "load", Some("wall_time")), Ok(()));
        assert_eq!(*store.filters.borrow(), vec![Some("load".to_string())]);

        store.filters.borrow_mut().clear();
        assert!(matches!(
            check_names(&store, "missing", None),
            Err(LookupError::UnknownMeasurement { .. })
        ));
        assert_eq!(
            *store.filters.borrow(),
            vec![Some("missing".to_string()), None]
        );
    }
}
