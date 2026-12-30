//! Pair frozen development predictions with observed phases without fitting them.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::domain::{Conditions, Run, RunId, Value};

/// Unique identity within a measurement, in workload, calibration,
/// configuration and attempt order.
pub type Key<'a> = [&'a str; 4];

/// One side of a phase comparison. No raw payload is exposed.
#[derive(Debug, PartialEq)]
pub struct Reading {
    /// Source run.
    pub id: RunId,
    /// Absent if the run did not record this phase.
    pub value: Option<f64>,
    /// Unknown when not recorded.
    pub completed: Option<bool>,
    /// Recording time, for checking prediction order.
    pub recorded_at_ms: i64,
}

/// Two independent records. Neither fills gaps in the other.
#[derive(Debug, PartialEq)]
pub struct Pair<'a> {
    /// Recorded group, identical across the two sides.
    pub group: Option<&'a str>,
    /// Shared conditions, including all key fields.
    pub conditions: &'a Conditions,
    /// Original prediction, if frozen.
    pub prediction: Option<Reading>,
    /// Later measurement, if attempted.
    pub observation: Option<Reading>,
}

/// A refusal identifies the offending run without copying private data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Missing key, wrong split or wrong measurement.
    Scope(RunId),
    /// Reused identifier or two records on the same side of one key.
    Duplicate(RunId),
    /// Conditions or groups disagree.
    Mismatch(RunId),
    /// Non-numeric phase, incorrect unit or malformed completion flag.
    Format(RunId),
    /// The prediction does not strictly precede the observation.
    Order(RunId),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scope(id) => write!(
                f,
                "run {} is out of scope (missing key, wrong split, or wrong measurement)",
                id.0
            ),
            Self::Duplicate(id) => write!(
                f,
                "run {} duplicates an identifier or a side of the same key",
                id.0
            ),
            Self::Mismatch(id) => write!(
                f,
                "run {} disagrees on group or conditions with its paired side",
                id.0
            ),
            Self::Format(id) => write!(
                f,
                "run {} has a non-numeric phase, wrong unit, or non-flag completed observation",
                id.0
            ),
            Self::Order(id) => write!(
                f,
                "run {} breaks prediction-before-observation timestamp ordering",
                id.0
            ),
        }
    }
}

impl std::error::Error for Refusal {}

fn key<'a>(run: &'a Run, measurement: &str) -> Result<Key<'a>, Refusal> {
    let get = |name: &str| {
        run.data
            .conditions
            .get(name)
            .map(String::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or(Refusal::Scope(run.id))
    };
    if run.data.measurement != measurement || get("split")? != "development" {
        return Err(Refusal::Scope(run.id));
    }
    Ok([
        get("workload")?,
        get("calibration")?,
        get("configuration")?,
        get("attempt")?,
    ])
}

fn reading(run: &Run, phase: &str, unit: &str) -> Result<Reading, Refusal> {
    let mut row = Reading {
        id: run.id,
        recorded_at_ms: run.data.recorded_at_ms,
        value: None,
        completed: None,
    };
    for o in &run.data.observations {
        if o.name == phase {
            match &o.value {
                Value::Number {
                    value,
                    unit: actual,
                    ..
                } if actual == unit => row.value = Some(*value),
                _ => return Err(Refusal::Format(run.id)),
            }
        }
        if o.name == "completed" {
            let Value::Flag(done) = o.value else {
                return Err(Refusal::Format(run.id));
            };
            row.completed = Some(done);
        }
    }
    Ok(row)
}

/// Query validated records from one store. Return the union of keys, retaining
/// failures and missing sides. Require exact conditions and units, without
/// converting values or using an observation to reconstruct a prediction.
pub fn join<'a>(
    frozen: &'a [Run],
    measured: &'a [Run],
    measurement: &str,
    phase: &str,
    unit: &str,
) -> Result<BTreeMap<Key<'a>, Pair<'a>>, Refusal> {
    let mut rows = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for (records, predicting) in [(frozen, true), (measured, false)] {
        for run in records {
            let k = key(run, measurement)?;
            if !ids.insert(run.id) {
                return Err(Refusal::Duplicate(run.id));
            }
            let pair = rows.entry(k).or_insert_with(|| Pair {
                group: run.data.group.as_deref(),
                conditions: &run.data.conditions,
                prediction: None,
                observation: None,
            });
            if pair.group != run.data.group.as_deref() || *pair.conditions != run.data.conditions {
                return Err(Refusal::Mismatch(run.id));
            }
            let side = if predicting {
                &mut pair.prediction
            } else {
                &mut pair.observation
            };
            if side.is_some() {
                return Err(Refusal::Duplicate(run.id));
            }
            *side = Some(reading(run, phase, unit)?);
            if let (Some(a), Some(b)) = (&pair.prediction, &pair.observation) {
                if a.recorded_at_ms >= b.recorded_at_ms {
                    return Err(Refusal::Order(run.id));
                }
            }
        }
    }
    Ok(rows)
}
