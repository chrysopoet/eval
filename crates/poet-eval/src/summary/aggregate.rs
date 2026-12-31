//! Per-group aggregation of observations over runs.

use std::collections::BTreeMap;

use crate::domain::{Direction, Kind, Run, Value, COMPLETED};
use crate::error::{StoreError, SummaryError};
use crate::store::ScanLimits;

use super::stats::{prediction_errors, spread, Spread};

/// The errors of one observation's predictions in a group, in percent of the predicted numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct PredictedSummary {
    /// The unit that all the predicted and measured numbers share.
    pub unit: String,
    /// The spread of `|measured - predicted| / |predicted| * 100`. Lower is better.
    pub error: Spread,
    /// Those errors themselves, for the rank test of [`super::compare_predicted`].
    pub errors: Vec<f64>,
    /// The spread of `(measured - predicted) / |predicted| * 100`: positive when the measured
    /// number is higher than the predicted one. It has no better direction.
    pub signed_error: Spread,
}

#[derive(Debug, Clone, PartialEq)]
/// The numbers of one observation in a group.
pub struct NumberSummary {
    /// The unit that all the numbers share.
    pub unit: String,
    /// Which way is better, the same for all the numbers.
    pub better: Direction,
    /// The spread of the numbers.
    pub spread: Spread,
    /// The numbers themselves, for the rank test of [`super::compare_numbers`].
    pub values: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq)]
/// The flags of one observation in a group.
pub struct FlagSummary {
    /// How many are true.
    pub completed: usize,
    /// How many there are.
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// How many runs of a group gave one text (ADR j3at).
pub struct TextCount {
    /// The text.
    pub value: String,
    /// How many runs gave it.
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// The texts of one observation in a group (ADR j3at).
pub struct TextSummary {
    /// How many runs gave a text.
    pub total: usize,
    /// Every distinct text with its count: the largest count first, then by text.
    pub values: Vec<TextCount>,
}

/// One group's summary of one observation.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupSummary {
    /// The group's name, or `run N` for a run that has no group.
    pub key: String,
    /// How many runs are in the group, the ones left out included.
    pub runs: usize,
    /// How many runs were left out because they did not pass; 0 when none, and always 0 with
    /// [`Runs::All`] and for the observation `completed`. The figures count the other runs.
    pub not_completed: usize,
    /// The numbers, when the observation is a number.
    pub number: Option<NumberSummary>,
    /// The flags, when the observation is a flag.
    pub flags: Option<FlagSummary>,
    /// The counted texts, when the observation is text (ADR j3at).
    pub texts: Option<TextSummary>,
    /// The errors of the predictions, when the observation is a predicted value.
    pub predicted: Option<PredictedSummary>,
}

impl GroupSummary {
    /// Whether this group has any figures of the observation: numbers, predictions, flags or texts.
    pub fn has_figures(&self) -> bool {
        self.number.is_some()
            || self.predicted.is_some()
            || self.flags.is_some()
            || self.texts.is_some()
    }
}

/// Which runs a summary reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runs {
    /// Every run except one that failed: it has the observation `completed` and that is false. A
    /// run with no `completed` observation has no notion of failing and always counts. The
    /// observation `completed` itself is read over every run, since counting failures is its
    /// purpose.
    Completed,
    /// Every run, failed ones included.
    All,
}

/// How many of `runs` completed and how many did not, by the rule `summary` leaves runs out by: a
/// run did not complete when its observation `completed` is false.
pub fn count_completed(runs: &[Run]) -> (usize, usize) {
    let not_completed = runs.iter().filter(|run| run.is_failed()).count();
    (runs.len() - not_completed, not_completed)
}

/// Summarises one observation of the given runs, one line per group. `which` says whether runs
/// that failed are read ([`Runs`]). Runs that do not carry the observation are skipped. A text
/// observation is counted: each distinct text with the runs that gave it (ADR j3at).
/// A group whose every run was left out is listed with no figures and its `not_completed` count.
/// Mixed units or kinds in one group are an error, not a guess.
pub fn summarise(
    runs: &[Run],
    observation: &str,
    which: Runs,
) -> Result<Vec<GroupSummary>, SummaryError> {
    summarise_refs(runs, observation, which)
}

pub(crate) fn summarise_refs<'a>(
    runs: impl IntoIterator<Item = &'a Run>,
    observation: &str,
    which: Runs,
) -> Result<Vec<GroupSummary>, SummaryError> {
    let mut scan = SummaryScan::new(observation, which);
    for run in runs {
        scan.add(run);
    }
    scan.finish()
}

/// A single-observation summary built from borrowed rows in store order.
/// Exact medians still need the values. Raw records and unrelated columns
/// can be dropped as soon as the visitor returns.
pub struct SummaryScan<'a> {
    observation: &'a str,
    which: Runs,
    groups: BTreeMap<String, Figures>,
}

impl<'a> SummaryScan<'a> {
    /// Start an empty scan with the same failure policy as [`summarise`].
    pub fn new(observation: &'a str, which: Runs) -> Self {
        Self {
            observation,
            which,
            groups: BTreeMap::new(),
        }
    }

    /// Visit one row. Errors are returned in group order at finish.
    pub fn add(&mut self, run: &Run) {
        let key = run.group_key();
        let group = if let Some(group) = self.groups.get_mut(key.as_ref()) {
            group
        } else {
            self.groups.entry(key.as_ref().to_owned()).or_default()
        };
        group.runs += 1;
        let skip =
            self.which == Runs::Completed && self.observation != COMPLETED && run.is_failed();
        if skip {
            group.not_completed += 1;
        }
        for o in &run.data.observations {
            if o.name == self.observation {
                group.present = true;
                if !skip && group.error.is_none() {
                    group.error = group.record(key.as_ref(), self.observation, &o.value).err();
                }
            }
        }
    }

    /// Approximate retained heap bytes for the accumulated groups, numbers, and text counts.
    pub fn retained_bytes(&self) -> usize {
        self.groups
            .iter()
            .map(|(k, g)| k.len() + std::mem::size_of::<String>() + g.retained_bytes())
            .sum()
    }

    /// Visit one row and enforce `limits.max_memory_bytes` against retained state.
    pub fn add_bounded(&mut self, run: &Run, limits: ScanLimits) -> Result<(), StoreError> {
        self.add(run);
        limits.check_memory(self.retained_bytes())
    }

    /// Finish after a successful scan. A missing observation yields no groups.
    pub fn finish(self) -> Result<Vec<GroupSummary>, SummaryError> {
        self.finish_groups(false)
    }

    /// Keep empty groups in a text report so an absent outcome is visible.
    pub(crate) fn finish_report(self) -> Result<Vec<GroupSummary>, SummaryError> {
        let text = self.groups.values().any(|g| !g.texts.is_empty());
        if text
            && self
                .groups
                .values()
                .any(|g| !g.values.is_empty() || g.total > 0 || !g.errors.is_empty())
        {
            return Err(SummaryError::MixedKinds {
                observation: self.observation.to_owned(),
                detail: "report mixes text with non-text figures across groups".to_string(),
            });
        }
        self.finish_groups(text)
    }

    fn finish_groups(self, include_missing: bool) -> Result<Vec<GroupSummary>, SummaryError> {
        self.groups
            .into_iter()
            .filter(|(_, group)| include_missing || group.present)
            .map(|(key, group)| group.finish(key, self.observation))
            .collect()
    }
}

#[derive(Default)]
struct Figures {
    runs: usize,
    not_completed: usize,
    present: bool,
    kind: Option<Kind>,
    error: Option<SummaryError>,
    values: Vec<f64>,
    number: Option<(String, Direction)>,
    passed: usize,
    total: usize,
    errors: Vec<f64>,
    signed_errors: Vec<f64>,
    predicted_unit: Option<String>,
    texts: BTreeMap<String, usize>,
}

impl Figures {
    fn retained_bytes(&self) -> usize {
        let texts_bytes: usize = self
            .texts
            .keys()
            .map(|k| k.len() + std::mem::size_of::<String>() + std::mem::size_of::<usize>())
            .sum();
        std::mem::size_of::<Self>()
            + self.values.len() * std::mem::size_of::<f64>()
            + self.errors.len() * std::mem::size_of::<f64>()
            + self.signed_errors.len() * std::mem::size_of::<f64>()
            + self.number.as_ref().map_or(0, |(u, _)| u.len())
            + self.predicted_unit.as_ref().map_or(0, String::len)
            + texts_bytes
    }

    fn record(&mut self, group_key: &str, name: &str, value: &Value) -> Result<(), SummaryError> {
        let kind = value.kind();
        match self.kind {
            None => self.kind = Some(kind),
            Some(existing) if existing == kind => {}
            Some(existing) => {
                return Err(SummaryError::MixedKinds {
                    observation: name.to_string(),
                    detail: format!(
                        "group '{group_key}' mixes {} and {}",
                        existing.name(),
                        kind.name()
                    ),
                });
            }
        }
        match value {
            Value::Number {
                value,
                unit,
                better,
            } => {
                match &self.number {
                    None => self.number = Some((unit.clone(), *better)),
                    Some((u, b)) if u == unit && b == better => {}
                    Some((u, b)) => {
                        return Err(SummaryError::MixedUnits {
                            observation: name.to_string(),
                            detail: format!(
                                "group '{group_key}': '{u}' ({}) vs '{unit}' ({})",
                                b.name(),
                                better.name()
                            ),
                        });
                    }
                }
                self.values.push(*value);
            }
            Value::Flag(flag) => {
                self.total += 1;
                self.passed += usize::from(*flag);
            }
            Value::Predicted {
                predicted,
                measured,
                unit,
            } => {
                match &self.predicted_unit {
                    None => self.predicted_unit = Some(unit.clone()),
                    Some(u) if u == unit => {}
                    Some(u) => {
                        return Err(SummaryError::MixedUnits {
                            observation: name.to_string(),
                            detail: format!("group '{group_key}': '{u}' vs '{unit}'"),
                        });
                    }
                }
                let (error, signed) = prediction_errors(name, *predicted, *measured)?;
                self.errors.push(error);
                self.signed_errors.push(signed);
            }
            Value::Text(text) => {
                if let Some(count) = self.texts.get_mut(text.as_str()) {
                    *count += 1;
                } else {
                    self.texts.insert(text.clone(), 1);
                }
            }
        }
        Ok(())
    }

    fn finish(self, key: String, name: &str) -> Result<GroupSummary, SummaryError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let kinds = [
            !self.values.is_empty(),
            self.total > 0,
            !self.errors.is_empty(),
            !self.texts.is_empty(),
        ];
        if kinds.iter().filter(|present| **present).count() > 1 {
            return Err(SummaryError::MixedKinds {
                observation: name.to_string(),
                detail: format!("group '{key}' mixes multiple kinds"),
            });
        }
        let number = self.number.and_then(|(unit, better)| {
            spread(&self.values).map(|spread| NumberSummary {
                unit,
                better,
                spread,
                values: self.values,
            })
        });
        let flags = (self.total > 0).then_some(FlagSummary {
            completed: self.passed,
            total: self.total,
        });
        let texts = (!self.texts.is_empty()).then(|| text_summary(self.texts));
        let predicted = match (
            self.predicted_unit,
            spread(&self.errors),
            spread(&self.signed_errors),
        ) {
            (Some(unit), Some(error), Some(signed_error)) => Some(PredictedSummary {
                unit,
                error,
                errors: self.errors,
                signed_error,
            }),
            _ => None,
        };
        Ok(GroupSummary {
            key,
            runs: self.runs,
            not_completed: self.not_completed,
            number,
            flags,
            texts,
            predicted,
        })
    }
}

/// The counted texts in their order: the largest count first, then by text.
fn text_summary(counts: BTreeMap<String, usize>) -> TextSummary {
    let mut values: Vec<TextCount> = counts
        .into_iter()
        .map(|(value, count)| TextCount { value, count })
        .collect();
    // The map is sorted by text, and the sort is stable, so equal counts keep that order.
    values.sort_by_key(|v| std::cmp::Reverse(v.count));
    TextSummary {
        total: values.iter().map(|v| v.count).sum(),
        values,
    }
}

/// Summarises every observation of the given runs (ADR yufv): one entry per name, in the order the
/// names first appear, each as [`summarise`] gives it, text included (ADR j3at). The first
/// observation that cannot be summarised is the error.
pub fn summarise_all(
    runs: &[Run],
    which: Runs,
) -> Result<Vec<(String, Vec<GroupSummary>)>, SummaryError> {
    let mut scan = AllSummaryScan::new(which);
    for run in runs {
        scan.add(run);
    }
    scan.finish()
}

/// Streaming single-pass accumulator for [`summarise_all`].
pub struct AllSummaryScan {
    which: Runs,
    order: Vec<String>,
    group_totals: BTreeMap<String, (usize, usize)>,
    per_observation: BTreeMap<String, BTreeMap<String, Figures>>,
}

impl AllSummaryScan {
    /// Start an empty scan with the same failure policy as [`summarise_all`].
    pub fn new(which: Runs) -> Self {
        Self {
            which,
            order: Vec::new(),
            group_totals: BTreeMap::new(),
            per_observation: BTreeMap::new(),
        }
    }

    /// Visit one row.
    pub fn add(&mut self, run: &Run) {
        let failed = run.is_failed();
        let key_cow = run.group_key();
        let totals = if let Some(totals) = self.group_totals.get_mut(key_cow.as_ref()) {
            totals
        } else {
            self.group_totals
                .entry(key_cow.as_ref().to_owned())
                .or_default()
        };
        totals.0 += 1;
        if failed {
            totals.1 += 1;
        }
        for o in &run.data.observations {
            let groups = if let Some(groups) = self.per_observation.get_mut(&o.name) {
                groups
            } else {
                self.order.push(o.name.clone());
                self.per_observation.entry(o.name.clone()).or_default()
            };
            let group = if let Some(group) = groups.get_mut(key_cow.as_ref()) {
                group
            } else {
                groups.entry(key_cow.as_ref().to_owned()).or_default()
            };
            group.present = true;
            let skip = self.which == Runs::Completed && o.name != COMPLETED && failed;
            if !skip && group.error.is_none() {
                group.error = group.record(key_cow.as_ref(), &o.name, &o.value).err();
            }
        }
    }

    /// Approximate retained heap bytes across all observations and groups.
    pub fn retained_bytes(&self) -> usize {
        let order_bytes: usize = self
            .order
            .iter()
            .map(|s| s.len() + std::mem::size_of::<String>())
            .sum();
        let totals_bytes: usize = self
            .group_totals
            .keys()
            .map(|k| k.len() + std::mem::size_of::<String>() + 2 * std::mem::size_of::<usize>())
            .sum();
        let obs_bytes: usize = self
            .per_observation
            .iter()
            .map(|(obs, groups)| {
                obs.len()
                    + std::mem::size_of::<String>()
                    + groups
                        .iter()
                        .map(|(k, g)| k.len() + std::mem::size_of::<String>() + g.retained_bytes())
                        .sum::<usize>()
            })
            .sum();
        order_bytes + totals_bytes + obs_bytes
    }

    /// Visit one row and enforce `limits.max_memory_bytes` against retained state.
    pub fn add_bounded(&mut self, run: &Run, limits: ScanLimits) -> Result<(), StoreError> {
        self.add(run);
        limits.check_memory(self.retained_bytes())
    }

    /// Finish and produce one `(observation, groups)` entry per observation in first-seen order.
    pub fn finish(mut self) -> Result<Vec<(String, Vec<GroupSummary>)>, SummaryError> {
        let mut results = Vec::with_capacity(self.order.len());
        for name in self.order {
            let groups = self.per_observation.remove(&name).unwrap_or_default();
            let mut summaries = Vec::with_capacity(groups.len());
            let count_failed = self.which == Runs::Completed && name != COMPLETED;
            for (key, mut group) in groups {
                if let Some(&(runs, failed)) = self.group_totals.get(&key) {
                    group.runs = runs;
                    group.not_completed = if count_failed { failed } else { 0 };
                }
                summaries.push(group.finish(key, &name)?);
            }
            results.push((name, summaries));
        }
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Observation, RunData, RunId};
    use crate::summary::compare_groups;

    fn timed(id: i64, group: &str, value: f64) -> Run {
        Run {
            id: RunId(id),
            data: RunData {
                measurement: "m".into(),
                group: Some(group.into()),
                recorded_at_ms: 0,
                conditions: Default::default(),
                observations: vec![Observation {
                    name: "prompt_ms".into(),
                    value: Value::Number {
                        value,
                        unit: "ms".into(),
                        better: Direction::LowerIsBetter,
                    },
                }],
                raw: None,
            },
        }
    }

    fn flag(id: i64, group: &str, value: bool) -> Run {
        Run {
            id: RunId(id),
            data: RunData {
                measurement: "m".into(),
                group: Some(group.into()),
                recorded_at_ms: 0,
                conditions: Default::default(),
                observations: vec![Observation {
                    name: "ok".into(),
                    value: Value::Flag(value),
                }],
                raw: None,
            },
        }
    }

    fn predicted_run(id: i64, group: &str, predicted: f64, measured: f64, unit: &str) -> Run {
        let mut run = timed(id, group, 0.0);
        run.data.observations = vec![Observation {
            name: "memory".into(),
            value: Value::Predicted {
                predicted,
                measured,
                unit: unit.into(),
            },
        }];
        run
    }

    fn run_with(
        id: i64,
        group: &str,
        passed: Option<bool>,
        mut observations: Vec<Observation>,
    ) -> Run {
        if let Some(flag) = passed {
            observations.push(Observation {
                name: COMPLETED.into(),
                value: Value::Flag(flag),
            });
        }
        Run {
            id: RunId(id),
            data: RunData {
                measurement: "m".into(),
                group: Some(group.into()),
                recorded_at_ms: 0,
                conditions: Default::default(),
                observations,
                raw: None,
            },
        }
    }

    fn ms(value: f64) -> Observation {
        Observation {
            name: "prompt_ms".into(),
            value: Value::Number {
                value,
                unit: "ms".into(),
                better: Direction::LowerIsBetter,
            },
        }
    }

    fn memory(predicted: f64, measured: f64) -> Observation {
        Observation {
            name: "memory".into(),
            value: Value::Predicted {
                predicted,
                measured,
                unit: "MiB".into(),
            },
        }
    }

    fn note(text: &str) -> Observation {
        Observation {
            name: "note".into(),
            value: Value::Text(text.into()),
        }
    }

    fn counts(group: &GroupSummary) -> Vec<(&str, usize)> {
        let texts = group.texts.as_ref().expect("texts");
        texts
            .values
            .iter()
            .map(|v| (v.value.as_str(), v.count))
            .collect()
    }

    #[test]
    fn summarise_all_gives_every_observation_in_the_order_it_first_appears() {
        let mut with_text = flag(3, "g1", true);
        with_text.data.observations.push(Observation {
            name: "note".into(),
            value: Value::Text("hi".into()),
        });
        let runs = vec![timed(1, "g1", 1.0), flag(2, "g1", false), with_text];
        let all = summarise_all(&runs, Runs::All).unwrap();
        let names: Vec<&str> = all.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["prompt_ms", "ok", "note"]);
        assert_eq!(all[0].1, summarise(&runs, "prompt_ms", Runs::All).unwrap());
        assert_eq!(all[1].1, summarise(&runs, "ok", Runs::All).unwrap());
        assert_eq!(all[2].1, summarise(&runs, "note", Runs::All).unwrap());
        assert!(summarise_all(&[], Runs::Completed).unwrap().is_empty());
    }

    #[test]
    fn summarise_all_reports_the_first_observation_that_cannot_be_summarised() {
        let mut mixed = timed(2, "g1", 2.0);
        mixed.data.observations[0].value = Value::Number {
            value: 2.0,
            unit: "s".into(),
            better: Direction::LowerIsBetter,
        };
        let runs = vec![timed(1, "g1", 1.0), mixed];
        assert!(matches!(
            summarise_all(&runs, Runs::All),
            Err(SummaryError::MixedUnits { ref observation, ref detail })
                if observation == "prompt_ms" && detail.contains("g1") && detail.contains("ms") && detail.contains('s')
        ));
    }

    #[test]
    fn summarise_groups_runs_and_skips_other_observations() {
        let runs = vec![
            timed(1, "g1", 1.0),
            timed(2, "g1", 3.0),
            timed(3, "g2", 10.0),
        ];
        let groups = summarise(&runs, "prompt_ms", Runs::Completed).unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].key, "g1");
        assert_eq!(groups[0].runs, 2);
        assert_eq!(groups[0].number.as_ref().unwrap().spread.median, 2.0);
        assert!(summarise(&runs, "missing", Runs::Completed)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn summarise_refuses_mixed_units() {
        let mut other = timed(2, "g1", 2.0);
        if let Value::Number { unit, .. } = &mut other.data.observations[0].value {
            *unit = "s".into();
        }
        let runs = vec![timed(1, "g1", 1.0), other];
        assert!(matches!(
            summarise(&runs, "prompt_ms", Runs::Completed),
            Err(SummaryError::MixedUnits { ref observation, .. }) if observation == "prompt_ms"
        ));
    }

    #[test]
    fn summarise_refuses_numbers_and_flags_in_one_group() {
        let mut flag = timed(2, "g1", 0.0);
        flag.data.observations[0].value = Value::Flag(true);
        let runs = vec![timed(1, "g1", 1.0), flag];
        assert!(matches!(
            summarise(&runs, "prompt_ms", Runs::Completed),
            Err(SummaryError::MixedKinds { ref observation, ref detail })
                if observation == "prompt_ms" && detail.contains("g1") && detail.contains("number") && detail.contains("flag")
        ));
    }

    #[test]
    fn summarise_gives_the_spread_of_the_error_and_of_the_signed_error() {
        let runs = vec![
            predicted_run(1, "g", 100.0, 101.0, "GB"),
            predicted_run(2, "g", 100.0, 96.0, "GB"),
            predicted_run(3, "g", 100.0, 100.0, "GB"),
        ];
        let groups = summarise(&runs, "memory", Runs::Completed).unwrap();
        assert_eq!(groups.len(), 1);
        let predicted = groups[0].predicted.as_ref().unwrap();
        assert_eq!(predicted.unit, "GB");
        assert_eq!(
            (
                predicted.error.count,
                predicted.error.min,
                predicted.error.median,
                predicted.error.max
            ),
            (3, 0.0, 1.0, 4.0)
        );
        assert_eq!(
            (
                predicted.signed_error.min,
                predicted.signed_error.median,
                predicted.signed_error.max
            ),
            (-4.0, 0.0, 1.0)
        );
        assert!(groups[0].number.is_none() && groups[0].flags.is_none());
    }

    #[test]
    fn summarise_refuses_predictions_with_different_units_or_of_zero() {
        let runs = vec![
            predicted_run(1, "g", 100.0, 101.0, "GB"),
            predicted_run(2, "g", 100.0, 101.0, "MB"),
        ];
        assert!(matches!(
            summarise(&runs, "memory", Runs::Completed),
            Err(SummaryError::MixedUnits { ref observation, .. }) if observation == "memory"
        ));
        let runs = vec![predicted_run(1, "g", 0.0, 1.0, "GB")];
        assert_eq!(
            summarise(&runs, "memory", Runs::Completed),
            Err(SummaryError::ZeroPrediction("memory".into()))
        );
    }

    #[test]
    fn summarise_refuses_predictions_mixed_with_numbers_or_flags() {
        let mut with_number = predicted_run(1, "g", 100.0, 101.0, "GB");
        with_number.data.observations.push(Observation {
            name: "memory".into(),
            value: Value::Number {
                value: 1.0,
                unit: "GB".into(),
                better: Direction::LowerIsBetter,
            },
        });
        assert!(matches!(
            summarise(&[with_number], "memory", Runs::Completed),
            Err(SummaryError::MixedKinds { ref observation, .. }) if observation == "memory"
        ));
        let mut with_flag = predicted_run(1, "g", 100.0, 101.0, "GB");
        with_flag.data.observations.push(Observation {
            name: "memory".into(),
            value: Value::Flag(true),
        });
        assert!(matches!(
            summarise(&[with_flag], "memory", Runs::Completed),
            Err(SummaryError::MixedKinds { ref observation, .. }) if observation == "memory"
        ));
    }

    #[test]
    fn text_is_counted_largest_first_then_by_text() {
        let runs: Vec<Run> = ["fault", "exited", "fault", "b", "a", "fault"]
            .iter()
            .enumerate()
            .map(|(i, t)| run_with(i as i64, "g", None, vec![note(t)]))
            .collect();
        let groups = summarise(&runs, "note", Runs::Completed).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(
            counts(&groups[0]),
            [("fault", 3), ("a", 1), ("b", 1), ("exited", 1)]
        );
        assert_eq!(groups[0].texts.as_ref().unwrap().total, 6);
        assert!(groups[0].number.is_none() && groups[0].flags.is_none());
    }

    #[test]
    fn text_counts_only_the_runs_that_completed_unless_all_are_asked() {
        let runs = vec![
            run_with(1, "g", Some(true), vec![note("exited")]),
            run_with(2, "g", Some(false), vec![note("fault")]),
        ];
        let read = summarise(&runs, "note", Runs::Completed).unwrap().remove(0);
        assert_eq!(counts(&read), [("exited", 1)]);
        assert_eq!(read.not_completed, 1);
        let every = summarise(&runs, "note", Runs::All).unwrap().remove(0);
        assert_eq!(counts(&every), [("exited", 1), ("fault", 1)]);
    }

    #[test]
    fn a_group_whose_texts_were_all_left_out_is_listed_with_no_figures() {
        let runs = vec![run_with(1, "g", Some(false), vec![note("fault")])];
        let group = summarise(&runs, "note", Runs::Completed).unwrap().remove(0);
        assert_eq!((group.not_completed, group.texts), (1, None));
    }

    #[test]
    fn text_and_a_number_in_one_group_are_mixed_kinds() {
        let mut texted = timed(2, "g", 1.0);
        texted.data.observations = vec![Observation {
            name: "prompt_ms".into(),
            value: Value::Text("slow".into()),
        }];
        assert!(matches!(
            summarise(&[timed(1, "g", 1.0), texted], "prompt_ms", Runs::All),
            Err(SummaryError::MixedKinds { ref observation, .. }) if observation == "prompt_ms"
        ));
    }

    #[test]
    fn numbers_of_failed_runs_are_left_out_and_counted() {
        let runs = vec![
            run_with(1, "g", Some(true), vec![ms(1.0)]),
            run_with(2, "g", Some(false), vec![ms(100.0)]),
            run_with(3, "g", None, vec![ms(3.0)]),
        ];
        let group = summarise(&runs, "prompt_ms", Runs::Completed)
            .unwrap()
            .remove(0);
        assert_eq!((group.runs, group.not_completed), (3, 1));
        let spread = group.number.unwrap().spread;
        assert_eq!((spread.count, spread.max, spread.median), (2, 3.0, 2.0));
    }

    #[test]
    fn predictions_of_failed_runs_are_left_out() {
        let runs = vec![
            run_with(1, "g", Some(true), vec![memory(100.0, 120.0)]),
            run_with(2, "g", Some(false), vec![memory(100.0, 300.0)]),
        ];
        let group = summarise(&runs, "memory", Runs::Completed)
            .unwrap()
            .remove(0);
        assert_eq!(group.not_completed, 1);
        let predicted = group.predicted.unwrap();
        assert_eq!((predicted.error.count, predicted.error.max), (1, 20.0));
    }

    #[test]
    fn flags_other_than_completed_of_failed_runs_are_left_out() {
        let flag = |value| Observation {
            name: "ready".into(),
            value: Value::Flag(value),
        };
        let runs = vec![
            run_with(1, "g", Some(true), vec![flag(true)]),
            run_with(2, "g", Some(false), vec![flag(false)]),
        ];
        let group = summarise(&runs, "ready", Runs::Completed)
            .unwrap()
            .remove(0);
        let flags = group.flags.unwrap();
        assert_eq!(
            (flags.completed, flags.total, group.not_completed),
            (1, 1, 1)
        );
    }

    #[test]
    fn runs_are_counted_as_completed_unless_their_completed_flag_is_false() {
        let runs = vec![
            run_with(1, "g", Some(true), vec![]),
            run_with(2, "g", Some(false), vec![]),
            run_with(3, "g", None, vec![]),
        ];
        assert_eq!(count_completed(&runs), (2, 1));
        assert_eq!(count_completed(&[]), (0, 0));
    }

    #[test]
    fn the_completed_observation_is_read_over_every_run() {
        let runs = vec![
            run_with(1, "g", Some(true), vec![]),
            run_with(2, "g", Some(false), vec![]),
            run_with(3, "g", Some(false), vec![]),
        ];
        for which in [Runs::Completed, Runs::All] {
            let group = summarise(&runs, COMPLETED, which).unwrap().remove(0);
            let flags = group.flags.unwrap();
            assert_eq!(
                (flags.completed, flags.total, group.not_completed),
                (1, 3, 0)
            );
        }
    }

    #[test]
    fn all_runs_read_gives_what_it_gave_before() {
        let runs = vec![
            run_with(1, "g", Some(true), vec![ms(1.0)]),
            run_with(2, "g", Some(false), vec![ms(100.0)]),
        ];
        let group = summarise(&runs, "prompt_ms", Runs::All).unwrap().remove(0);
        assert_eq!((group.runs, group.not_completed), (2, 0));
        assert_eq!(group.number.unwrap().spread.count, 2);
    }

    #[test]
    fn a_group_whose_every_run_failed_is_listed_with_no_figures() {
        let runs = vec![
            run_with(1, "bad", Some(false), vec![ms(5.0), memory(1.0, 2.0)]),
            run_with(2, "bad", Some(false), vec![ms(6.0)]),
            run_with(3, "good", Some(true), vec![ms(1.0)]),
        ];
        let groups = summarise(&runs, "prompt_ms", Runs::Completed).unwrap();
        assert_eq!(groups.len(), 2);
        let bad = &groups[0];
        assert_eq!(
            (bad.key.as_str(), bad.runs, bad.not_completed),
            ("bad", 2, 2)
        );
        assert!(bad.number.is_none() && bad.flags.is_none() && bad.predicted.is_none());
        assert_eq!(
            compare_groups("prompt_ms", bad, &groups[1]),
            Err(SummaryError::NoFigures("prompt_ms".into()))
        );
        assert!(summarise(&runs, "missing", Runs::Completed)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn mixed_kinds_is_detected_eagerly_before_later_unit_mismatches() {
        let mut flag_run = timed(2, "g", 0.0);
        flag_run.data.observations[0].value = Value::Flag(true);
        let mut other_unit = timed(3, "g", 2.0);
        other_unit.data.observations[0].value = Value::Number {
            value: 2.0,
            unit: "s".into(),
            better: Direction::LowerIsBetter,
        };
        let runs = vec![timed(1, "g", 1.0), flag_run, other_unit];
        assert!(matches!(
            summarise(&runs, "prompt_ms", Runs::All),
            Err(SummaryError::MixedKinds { ref observation, .. }) if observation == "prompt_ms"
        ));
    }
}
