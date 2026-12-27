//! Read-only evidence from a caller-selected development fixture.
//! The caller controls access to the records and the observation names.

use crate::domain::{Conditions, Run, RunId, Value};
use crate::error::SummaryError;
use crate::summary::{summarise_refs, GroupSummary, Runs};

/// Coverage for one development attempt, including incompatible attempts.
#[derive(Debug, PartialEq)]
pub struct Attempt<'a> {
    /// Stable local record identifier.
    pub id: RunId,
    /// Recorded interface, if any.
    pub group: Option<&'a str>,
    /// Recorded development conditions, never the raw input.
    pub conditions: &'a Conditions,
    /// Whether every condition agrees and the run names a group.
    pub comparable: bool,
    /// Whether the requested observation was recorded, even on failure.
    pub observed: bool,
    /// Completion flag when recorded.
    pub completed: Option<bool>,
    /// Timeout flag when recorded.
    pub timed_out: Option<bool>,
}

/// A summary retains the coverage needed to interpret missing figures.
#[derive(Debug)]
pub struct Evidence<'a> {
    /// One row per matching development run, in input order.
    pub attempts: Vec<Attempt<'a>>,
    /// Standard Ledgerbook summaries for the comparable subset.
    pub groups: Vec<GroupSummary>,
}

/// Select one measurement from validated records with `split=development`.
/// Require exact condition equality, including revision and limits. Vary only
/// the group. Summaries use normal completion rules, so query `completed`
/// separately for the denominator. An absent observation has no figures.
pub fn query<'a>(
    runs: &'a [Run],
    measurement: &str,
    conditions: &Conditions,
    observation: &str,
) -> Result<Evidence<'a>, SummaryError> {
    let mut attempts = Vec::new();
    let mut selected = Vec::new();
    for run in runs {
        let data = &run.data;
        if data.measurement != measurement
            || data.conditions.get("split").map(String::as_str) != Some("development")
        {
            continue;
        }
        let flag = |name| {
            data.observations.iter().find_map(|o| match o.value {
                Value::Flag(value) if o.name == name => Some(value),
                _ => None,
            })
        };
        let comparable = &data.conditions == conditions && data.group.is_some();
        attempts.push(Attempt {
            id: run.id,
            group: data.group.as_deref(),
            conditions: &data.conditions,
            comparable,
            observed: data.observations.iter().any(|o| o.name == observation),
            completed: flag("completed"),
            timed_out: flag("timed_out"),
        });
        if comparable {
            selected.push(run);
        }
    }
    Ok(Evidence {
        attempts,
        groups: summarise_refs(selected, observation, Runs::Completed)?,
    })
}
