//! Test support for ledgerbook: an in-memory store, run fixtures, and the contract that every store
//! passes. Each store runs the contract on a fresh, empty store.

// Every public item is documented: a product that depends on ledgerbook reads this API in rustdoc.
#![warn(missing_docs)]

pub mod generate;
pub mod mutate;

pub use proptest;
use proptest::strategy::Strategy;
use proptest::test_runner::{Config, RngAlgorithm, TestCaseError, TestRng, TestRunner};

/// Checks a property over generated values. It is deterministic: the values are the same on every
/// run, so a failure is replayed by running the test again, and no file of past failures is kept
/// (principle 0003: no test depends on chance).
pub fn property<S: Strategy>(strategy: S, test: impl Fn(S::Value) -> Result<(), TestCaseError>) {
    let config = Config {
        cases: 512,
        failure_persistence: None,
        ..Config::default()
    };
    let rng = TestRng::deterministic_rng(RngAlgorithm::ChaCha);
    let mut runner = TestRunner::new_with_rng(config, rng);
    if let Err(failure) = runner.run(&strategy, test) {
        panic!("{failure}");
    }
}

use ledgerbook::domain::{Conditions, Direction, Observation, Run, RunData, RunId, Value};
use ledgerbook::error::StoreError;
use ledgerbook::store::{Filter, RunStore};

#[derive(Default)]
/// A store that keeps its runs in memory. It passes the same contract as the SQLite store.
pub struct InMemoryStore {
    runs: Vec<Run>,
}

impl RunStore for InMemoryStore {
    fn insert(&mut self, data: RunData) -> Result<RunId, StoreError> {
        let id = RunId(self.runs.len() as i64 + 1);
        self.runs.push(Run { id, data });
        Ok(id)
    }

    fn get(&self, id: RunId) -> Result<Run, StoreError> {
        self.runs
            .iter()
            .find(|run| run.id == id)
            .cloned()
            .ok_or(StoreError::NotFound(id))
    }

    fn list(&self, filter: &Filter) -> Result<Vec<Run>, StoreError> {
        let matching: Vec<&Run> = self.runs.iter().filter(|run| filter.matches(run)).collect();
        let skipped = filter
            .limit
            .map_or(0, |limit| matching.len().saturating_sub(limit));
        Ok(matching.into_iter().skip(skipped).cloned().collect())
    }
}

fn conditions(pairs: &[(&str, &str)]) -> Conditions {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// A valid run with one number observation, `prompt_ms`, under the condition `cache=warm`.
pub fn number_run(measurement: &str, group: Option<&str>, value: f64) -> RunData {
    RunData {
        measurement: measurement.to_string(),
        group: group.map(str::to_string),
        recorded_at_ms: 1_700_000_000_000,
        conditions: conditions(&[("cache", "warm")]),
        observations: vec![Observation {
            name: "prompt_ms".into(),
            value: Value::Number {
                value,
                unit: "ms".into(),
                better: Direction::LowerIsBetter,
            },
        }],
        raw: None,
    }
}

/// A valid run with one observation of each kind, for round-trip checks.
pub fn all_kinds_run() -> RunData {
    RunData {
        measurement: "all-kinds".into(),
        group: Some("g".into()),
        recorded_at_ms: 42,
        conditions: conditions(&[("cache", "warm"), ("os", "macos")]),
        observations: vec![
            Observation {
                name: "sum".into(),
                value: Value::Number {
                    value: 0.1 + 0.2,
                    unit: "s".into(),
                    better: Direction::HigherIsBetter,
                },
            },
            Observation {
                name: "passed".into(),
                value: Value::Flag(false),
            },
            Observation {
                name: "answer".into(),
                value: Value::Text("ok, ünïcode".into()),
            },
            Observation {
                name: "ready".into(),
                value: Value::Predicted {
                    predicted: 2.0,
                    measured: 2.3,
                    unit: "s".into(),
                },
            },
        ],
        raw: Some("{\"as\":\"given\"}".into()),
    }
}

/// What every store must do. Panics on the first broken rule.
pub fn run_store_contract<S: RunStore>(store: &mut S) {
    let full = all_kinds_run();
    let full_id = store.insert(full.clone()).expect("insert a full run");
    let got = store.get(full_id).expect("get the full run");
    assert_eq!(got.id, full_id, "ids are returned as stored");
    assert_eq!(
        got.data, full,
        "a stored run comes back unchanged, with every kind and the raw input"
    );

    let mut without_raw = number_run("cold-load", Some("g1"), 1.0);
    without_raw.raw = None;
    let id_a = store
        .insert(without_raw.clone())
        .expect("insert a run without raw input");
    assert_eq!(
        store.get(id_a).expect("get").data,
        without_raw,
        "a missing raw input stays missing"
    );

    let id_b = store
        .insert(number_run("cold-load", Some("g2"), 2.0))
        .expect("insert");
    let id_c = store
        .insert(number_run("other", None, 3.0))
        .expect("insert");

    assert_eq!(
        store.get(RunId(9_999)),
        Err(StoreError::NotFound(RunId(9_999))),
        "an unknown id is not found"
    );

    let ids = |runs: Vec<Run>| runs.iter().map(|run| run.id).collect::<Vec<_>>();
    assert_eq!(
        ids(store.list(&Filter::default()).expect("list all")),
        vec![full_id, id_a, id_b, id_c],
        "all runs, in the order they were stored"
    );
    let by_measurement = Filter {
        measurement: Some("cold-load".into()),
        ..Filter::default()
    };
    assert_eq!(
        ids(store.list(&by_measurement).expect("list")),
        vec![id_a, id_b]
    );
    let by_group = Filter {
        group: Some("g2".into()),
        ..Filter::default()
    };
    assert_eq!(ids(store.list(&by_group).expect("list")), vec![id_b]);
    let by_condition = Filter {
        conditions: conditions(&[("cache", "cold")]),
        ..Filter::default()
    };
    assert!(
        store.list(&by_condition).expect("list").is_empty(),
        "no run has cache=cold"
    );
    let by_both = Filter {
        measurement: Some("cold-load".into()),
        conditions: conditions(&[("cache", "warm")]),
        ..Filter::default()
    };
    assert_eq!(ids(store.list(&by_both).expect("list")), vec![id_a, id_b]);

    // A limit keeps the newest runs that match, still oldest first.
    let newest = |limit: usize, filter: &Filter| Filter {
        limit: Some(limit),
        ..filter.clone()
    };
    let list = |filter: Filter| ids(store.list(&filter).expect("list"));
    assert_eq!(list(newest(2, &Filter::default())), vec![id_b, id_c]);
    assert_eq!(list(newest(1, &Filter::default())), vec![id_c]);
    assert_eq!(list(newest(1, &by_measurement)), vec![id_b]);
    assert_eq!(list(newest(1, &by_both)), vec![id_b]);
    assert_eq!(
        list(newest(99, &Filter::default())),
        vec![full_id, id_a, id_b, id_c],
        "a limit above the count changes nothing"
    );
    assert!(
        list(newest(0, &Filter::default())).is_empty(),
        "a limit of none returns none"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_in_memory_store_passes_the_store_contract() {
        run_store_contract(&mut InMemoryStore::default());
    }
}
