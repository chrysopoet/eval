//! Requirement checks on summarised runs and group comparisons.

use std::collections::BTreeSet;

use crate::domain::{Direction, Run, Value, COMPLETED};
use crate::error::SummaryError;

use super::{GroupComparison, GroupSummary, Runs, Side};

/// Refuses to compare an observation that the runs carry only as text, which cannot be compared at
/// all (`NotNumeric`). An observation that no run carries, or that some run carries as a number,
/// flag or prediction, is not refused here.
pub fn check_comparable(runs: &[Run], observation: &str) -> Result<(), SummaryError> {
    let mut kinds = runs
        .iter()
        .flat_map(|run| run.data.observations.iter())
        .filter(|o| o.name == observation)
        .peekable();
    if kinds.peek().is_some() && kinds.all(|o| matches!(o.value, Value::Text(_))) {
        return Err(SummaryError::NotNumeric {
            observation: observation.to_string(),
            found: "text".to_string(),
            group: None,
        });
    }
    Ok(())
}

/// Whether every run read completed, for `summary --require-completed` (ADR j3at).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedCheck {
    /// How many runs were read.
    pub runs: usize,
    /// How many of them failed: they have the observation `completed`, and it is false.
    pub failed: usize,
    /// Whether it holds: at least one run was read, and none failed.
    pub met: bool,
}

/// Checks that every run read completed. A run with no `completed` observation has no notion of
/// failing and counts as passed, as for [`Runs::Completed`]. No run read does not hold it, so a
/// filter that matches nothing never passes a check.
pub fn check_completed(runs: &[Run]) -> CompletedCheck {
    let mut scan = CompletedScan::default();
    for run in runs {
        scan.add(run);
    }
    scan.finish()
}

/// Streaming accumulator for [`check_completed`].
#[derive(Default)]
pub struct CompletedScan {
    runs: usize,
    failed: usize,
}

impl CompletedScan {
    /// Visit one run.
    pub fn add(&mut self, run: &Run) {
        self.runs += 1;
        if run.is_failed() {
            self.failed += 1;
        }
    }

    /// Finish and produce the [`CompletedCheck`].
    pub fn finish(self) -> CompletedCheck {
        CompletedCheck {
            runs: self.runs,
            failed: self.failed,
            met: self.runs > 0 && self.failed == 0,
        }
    }
}

/// Whether the runs read gave one value of an observation, for `summary --require-one-value`
/// (ADR j3at).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OneValueCheck {
    /// The observation.
    pub observation: String,
    /// How many runs read carry it.
    pub runs: usize,
    /// How many distinct values they gave: a number with its unit, a flag, a text or a prediction.
    pub values: usize,
    /// Whether it holds: at least one run carries it, and every one gave the same value.
    pub met: bool,
}

/// Checks that every run read that carries `observation` gave the same value, across every group:
/// the same digest from every install, say. `which` says whether runs that failed are read, as for
/// [`super::summarise`].
pub fn check_one_value(runs: &[Run], observation: &str, which: Runs) -> OneValueCheck {
    let mut scan = OneValueScan::new(observation, which);
    for run in runs {
        scan.add(run);
    }
    scan.finish()
}

/// Canonical total-order key for [`Value`] matching `PartialEq` (including `-0.0 == 0.0`).
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum ValueKey {
    Number {
        value: u64,
        unit: String,
        better: u8,
    },
    Flag(bool),
    Text(String),
    Predicted {
        predicted: u64,
        measured: u64,
        unit: String,
    },
}

fn canonical_f64_bits(v: f64) -> u64 {
    if v == 0.0 {
        0.0_f64.to_bits()
    } else if v.is_nan() {
        f64::NAN.to_bits()
    } else {
        v.to_bits()
    }
}

fn direction_tag(direction: Direction) -> u8 {
    match direction {
        Direction::LowerIsBetter => 0,
        Direction::HigherIsBetter => 1,
        Direction::NoPreference => 2,
    }
}

impl ValueKey {
    fn from_value(value: &Value) -> Self {
        match value {
            Value::Number {
                value,
                unit,
                better,
            } => Self::Number {
                value: canonical_f64_bits(*value),
                unit: unit.clone(),
                better: direction_tag(*better),
            },
            Value::Flag(flag) => Self::Flag(*flag),
            Value::Text(text) => Self::Text(text.clone()),
            Value::Predicted {
                predicted,
                measured,
                unit,
            } => Self::Predicted {
                predicted: canonical_f64_bits(*predicted),
                measured: canonical_f64_bits(*measured),
                unit: unit.clone(),
            },
        }
    }
}

/// Streaming accumulator for [`check_one_value`].
pub struct OneValueScan<'a> {
    observation: &'a str,
    which: Runs,
    distinct: BTreeSet<ValueKey>,
    carried: usize,
}

impl<'a> OneValueScan<'a> {
    /// Start an empty scan with the same failure policy as [`check_one_value`].
    pub fn new(observation: &'a str, which: Runs) -> Self {
        Self {
            observation,
            which,
            distinct: BTreeSet::new(),
            carried: 0,
        }
    }

    /// Visit one run.
    pub fn add(&mut self, run: &Run) {
        if self.which == Runs::Completed && self.observation != COMPLETED && run.is_failed() {
            return;
        }
        for o in &run.data.observations {
            if o.name == self.observation {
                self.carried += 1;
                self.distinct.insert(ValueKey::from_value(&o.value));
            }
        }
    }

    /// Finish and produce the [`OneValueCheck`].
    pub fn finish(self) -> OneValueCheck {
        OneValueCheck {
            observation: self.observation.to_string(),
            runs: self.carried,
            values: self.distinct.len(),
            met: self.distinct.len() == 1,
        }
    }
}

/// Whether the median of an observation is at most a bound in every group that has figures of it,
/// for `summary --require-median-at-most` (ADR 2etn).
#[derive(Debug, Clone, PartialEq)]
pub struct MedianBoundCheck {
    /// The observation.
    pub observation: String,
    /// The bound, in the observation's unit.
    pub bound: f64,
    /// How many groups have figures of the observation.
    pub groups: usize,
    /// The groups whose median is over the bound, in the order of the summary.
    pub over: Vec<String>,
    /// Whether it holds: at least one group has figures, and none is over the bound.
    pub met: bool,
}

/// A bound on a median: a number, and the unit it is written in. Without a unit it is in the
/// observation's own unit, which is allowed only where a wrong guess cannot go unseen (see
/// [`check_median_at_most`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Bound {
    /// The number.
    pub value: f64,
    /// The unit the number is written in, such as `MiB`, or `None`.
    pub unit: Option<String>,
}

impl Bound {
    /// A bound in the observation's own unit.
    pub fn number(value: f64) -> Self {
        Self { value, unit: None }
    }

    /// A bound written in `unit`.
    pub fn in_unit(value: f64, unit: &str) -> Self {
        Self {
            value,
            unit: Some(unit.to_string()),
        }
    }
}

/// Checks that the median of `observation` is at most `bound` in every group of `groups` that has
/// figures of it. The groups are those [`super::summarise`] gives for the observation. An
/// observation of flags, text or predictions is refused as [`SummaryError::NotNumeric`]: only
/// numbers have a median in their unit.
///
/// A bound with a unit is converted to the observation's unit ([`crate::unit`]); a unit that does
/// not convert is refused as [`SummaryError::UnitMismatch`]. A bound without a unit is in the
/// observation's unit, except for a memory size, which is refused as
/// [`SummaryError::UnitRequired`]: a bound in bytes against a figure in MiB is always met. The
/// check's `bound` is in the observation's unit.
pub fn check_median_at_most(
    groups: &[GroupSummary],
    observation: &str,
    bound: &Bound,
) -> Result<MedianBoundCheck, SummaryError> {
    if !bound.value.is_finite() {
        return Err(SummaryError::OutOfRange(observation.to_string()));
    }
    let mut counted = 0;
    let mut over = Vec::new();
    let mut expected_unit: Option<(&str, &str)> = None;
    let mut in_unit = bound.value;
    for group in groups {
        let non_numeric = if group.flags.is_some() {
            Some("flags")
        } else if group.texts.is_some() {
            Some("text")
        } else if group.predicted.is_some() {
            Some("predictions")
        } else {
            None
        };
        if let Some(found) = non_numeric {
            return Err(SummaryError::NotNumeric {
                observation: observation.to_string(),
                found: found.to_string(),
                group: Some(group.key.clone()),
            });
        }
        if let Some(numbers) = &group.number {
            if let Some((unit, first_group)) = expected_unit {
                if unit != numbers.unit.as_str() {
                    return Err(SummaryError::MixedUnits {
                        observation: observation.to_string(),
                        detail: format!(
                            "group '{}' has '{}' and group '{}' has '{}'",
                            first_group, unit, group.key, numbers.unit
                        ),
                    });
                }
            } else {
                expected_unit = Some((numbers.unit.as_str(), group.key.as_str()));
                in_unit = match &bound.unit {
                    Some(unit) => crate::unit::convert(bound.value, unit, &numbers.unit)
                        .ok_or_else(|| SummaryError::UnitMismatch {
                            observation: observation.to_string(),
                            bound_unit: unit.clone(),
                            observation_unit: numbers.unit.clone(),
                        })?,
                    None if crate::unit::is_memory(&numbers.unit) => {
                        return Err(SummaryError::UnitRequired {
                            observation: observation.to_string(),
                            unit: numbers.unit.clone(),
                        });
                    }
                    None => bound.value,
                };
                if !in_unit.is_finite() {
                    return Err(SummaryError::OutOfRange(observation.to_string()));
                }
            }
            counted += 1;
            if numbers.spread.median > in_unit {
                over.push(group.key.clone());
            }
        }
    }
    Ok(MedianBoundCheck {
        observation: observation.to_string(),
        bound: in_unit,
        groups: counted,
        met: counted > 0 && over.is_empty(),
        over,
    })
}

/// Whether `side` is not worse than the other group by more than `tolerance_percent` of the other
/// group's median, for `compare --require-not-worse --tolerance` (ADR 2etn). It holds whenever
/// [`GroupComparison::not_worse`] does. When the verdict names the other group as better, it holds
/// if `side`'s median is worse by at most the tolerance, in the observation's direction; for
/// predictions, by the median of the errors. Flags have no median, and are refused as
/// [`SummaryError::NoTolerance`].
pub fn not_worse_within(
    observation: &str,
    a: &GroupSummary,
    b: &GroupSummary,
    compared: &GroupComparison,
    side: Side,
    tolerance_percent: f64,
) -> Result<bool, SummaryError> {
    if !tolerance_percent.is_finite() || tolerance_percent < 0.0 {
        return Err(SummaryError::OutOfRange(observation.to_string()));
    }
    if matches!(compared, GroupComparison::Flags(_)) {
        return Err(SummaryError::NoTolerance(observation.to_string()));
    }
    if compared.not_worse(side) {
        return Ok(true);
    }
    let (mine, other) = match side {
        Side::A => (a, b),
        Side::B => (b, a),
    };
    let median_and_direction = |group: &GroupSummary| match (&group.number, &group.predicted) {
        (Some(numbers), _) => Some((numbers.spread.median, numbers.better)),
        (None, Some(predicted)) => Some((predicted.error.median, Direction::LowerIsBetter)),
        (None, None) => None,
    };
    let (Some((mine, direction)), Some((other, _))) =
        (median_and_direction(mine), median_and_direction(other))
    else {
        return Err(SummaryError::NoFigures(observation.to_string()));
    };
    let worse_by = match direction {
        Direction::LowerIsBetter => mine - other,
        Direction::HigherIsBetter => other - mine,
        Direction::NoPreference => return Ok(true),
    };
    let percent = worse_by / other.abs() * 100.0;
    if !percent.is_finite() {
        return Err(SummaryError::OutOfRange(observation.to_string()));
    }
    Ok(percent <= tolerance_percent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Observation, RunData, RunId};
    use crate::summary::{compare_groups, summarise};

    fn run_of(passed: Option<bool>, digest: Option<&str>) -> Run {
        let mut observations = Vec::new();
        if let Some(flag) = passed {
            observations.push(Observation {
                name: COMPLETED.into(),
                value: Value::Flag(flag),
            });
        }
        if let Some(text) = digest {
            observations.push(Observation {
                name: "digest".into(),
                value: Value::Text(text.into()),
            });
        }
        Run {
            id: RunId(1),
            data: RunData {
                measurement: "m".into(),
                group: None,
                recorded_at_ms: 0,
                conditions: Default::default(),
                observations,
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

    #[test]
    fn every_run_read_completed_holds_only_when_some_run_was_read_and_none_failed() {
        let ok = [run_of(Some(true), None), run_of(None, None)];
        assert_eq!(
            check_completed(&ok),
            CompletedCheck {
                runs: 2,
                failed: 0,
                met: true
            }
        );
        let one_failed = [run_of(Some(true), None), run_of(Some(false), None)];
        assert_eq!(
            check_completed(&one_failed),
            CompletedCheck {
                runs: 2,
                failed: 1,
                met: false
            }
        );
        assert!(
            !check_completed(&[]).met,
            "no run read never passes a check"
        );
    }

    #[test]
    fn one_value_holds_when_every_run_read_gave_the_same_value() {
        let same = [run_of(Some(true), Some("a")), run_of(Some(true), Some("a"))];
        let check = check_one_value(&same, "digest", Runs::Completed);
        assert_eq!((check.runs, check.values, check.met), (2, 1, true));
        let two = [run_of(Some(true), Some("a")), run_of(Some(true), Some("b"))];
        assert!(!check_one_value(&two, "digest", Runs::Completed).met);
        assert!(
            !check_one_value(&same, "absent", Runs::Completed).met,
            "no value is not one value"
        );
    }

    #[test]
    fn one_value_leaves_out_failed_runs_unless_every_run_is_read() {
        let runs = [
            run_of(Some(true), Some("a")),
            run_of(Some(false), Some("b")),
        ];
        assert!(check_one_value(&runs, "digest", Runs::Completed).met);
        let all = check_one_value(&runs, "digest", Runs::All);
        assert_eq!((all.values, all.met), (2, false));
    }

    #[test]
    fn an_observation_carried_only_as_text_cannot_be_compared() {
        let mut texted = flag(1, "a", true);
        texted.data.observations = vec![Observation {
            name: "note".into(),
            value: Value::Text("hi".into()),
        }];
        assert_eq!(
            check_comparable(std::slice::from_ref(&texted), "note"),
            Err(SummaryError::NotNumeric {
                observation: "note".into(),
                found: "text".into(),
                group: None,
            })
        );
        assert_eq!(check_comparable(&[flag(2, "a", true)], "ok"), Ok(()));
        assert_eq!(check_comparable(&[texted], "missing"), Ok(()));
    }

    #[test]
    fn a_median_bound_holds_only_when_every_group_with_figures_is_at_or_under_it() {
        let runs = [
            run_with(1, "fast", Some(true), vec![ms(10.0)]),
            run_with(2, "fast", Some(true), vec![ms(12.0)]),
            run_with(3, "fast", Some(true), vec![ms(14.0)]),
            run_with(4, "slow", Some(true), vec![ms(20.0)]),
            run_with(5, "slow", Some(true), vec![ms(22.0)]),
            run_with(6, "slow", Some(true), vec![ms(24.0)]),
            run_with(7, "none", Some(true), vec![]),
        ];
        let groups = summarise(&runs, "prompt_ms", Runs::Completed).unwrap();
        let at = check_median_at_most(&groups, "prompt_ms", &Bound::number(22.0)).unwrap();
        assert_eq!(
            (at.groups, at.met, at.over.len()),
            (2, true, 0),
            "the bound itself is met"
        );
        let under = check_median_at_most(&groups, "prompt_ms", &Bound::number(21.0)).unwrap();
        assert!(!under.met);
        assert_eq!(under.over, ["slow"]);
        let nothing = check_median_at_most(&[], "prompt_ms", &Bound::number(1.0)).unwrap();
        assert!(!nothing.met, "no group with figures never meets a bound");
        let flags = summarise(&runs, COMPLETED, Runs::Completed).unwrap();
        assert_eq!(
            check_median_at_most(&flags, COMPLETED, &Bound::number(1.0)),
            Err(SummaryError::NotNumeric {
                observation: COMPLETED.into(),
                found: "flags".into(),
                group: Some("fast".into()),
            })
        );
        let predicted = [run_with(8, "p", None, vec![memory(10.0, 11.0)])];
        let predicted = summarise(&predicted, "memory", Runs::Completed).unwrap();
        assert_eq!(
            check_median_at_most(&predicted, "memory", &Bound::number(1.0)),
            Err(SummaryError::NotNumeric {
                observation: "memory".into(),
                found: "predictions".into(),
                group: Some("p".into()),
            })
        );
    }

    #[test]
    fn a_median_bound_on_a_memory_size_needs_a_unit_and_is_converted() {
        let mib = |value: f64| Observation {
            name: "peak".into(),
            value: Value::Number {
                value,
                unit: "MiB".into(),
                better: Direction::LowerIsBetter,
            },
        };
        let runs = [run_with(1, "g", Some(true), vec![mib(13_699.0)])];
        let groups = summarise(&runs, "peak", Runs::Completed).unwrap();
        let bound = |bound: Bound| check_median_at_most(&groups, "peak", &bound);

        assert_eq!(
            bound(Bound::number(19_069_665_280.0)),
            Err(SummaryError::UnitRequired {
                observation: "peak".into(),
                unit: "MiB".into(),
            })
        );
        let in_bytes = bound(Bound::in_unit(19_069_665_280.0, "bytes")).unwrap();
        assert_eq!((in_bytes.met, in_bytes.bound), (true, 18_186.25));
        let small_bytes = bound(Bound::in_unit(1_048_576.0 * 13_000.0, "bytes")).unwrap();
        assert!(!small_bytes.met, "a bound in bytes is now able to fail");
        assert_eq!(small_bytes.over, ["g"]);
        let gib = bound(Bound::in_unit(12.0, "GiB")).unwrap();
        assert_eq!((gib.met, gib.bound), (false, 12_288.0));
        assert!(bound(Bound::in_unit(13_699.0, "MiB")).unwrap().met);
        assert_eq!(
            bound(Bound::in_unit(1.0, "ms")),
            Err(SummaryError::UnitMismatch {
                observation: "peak".into(),
                bound_unit: "ms".into(),
                observation_unit: "MiB".into(),
            })
        );

        let times = [run_with(2, "t", Some(true), vec![ms(5.0)])];
        let times = summarise(&times, "prompt_ms", Runs::Completed).unwrap();
        assert!(
            check_median_at_most(&times, "prompt_ms", &Bound::number(5.0))
                .unwrap()
                .met
        );
        assert_eq!(
            check_median_at_most(&times, "prompt_ms", &Bound::in_unit(5.0, "MiB")),
            Err(SummaryError::UnitMismatch {
                observation: "prompt_ms".into(),
                bound_unit: "MiB".into(),
                observation_unit: "ms".into(),
            })
        );
    }

    #[test]
    fn a_tolerance_allows_the_other_group_better_by_at_most_that_percent_of_its_median() {
        let group = |runs: &[Run], name: &str, key: &str| {
            summarise(runs, name, Runs::Completed)
                .unwrap()
                .into_iter()
                .find(|g| g.key == key)
                .unwrap()
        };
        let runs: Vec<Run> = [(1, "host", 100.0), (2, "host", 101.0), (3, "host", 102.0)]
            .into_iter()
            .chain([
                (4, "image", 120.0),
                (5, "image", 121.0),
                (6, "image", 122.0),
            ])
            .map(|(id, key, value)| run_with(id, key, Some(true), vec![ms(value)]))
            .collect();
        let (host, image) = (
            group(&runs, "prompt_ms", "host"),
            group(&runs, "prompt_ms", "image"),
        );
        let compared = compare_groups("prompt_ms", &host, &image).unwrap();
        assert_eq!(compared.favoured(), Some(Side::A));
        let within = |side, tolerance| {
            not_worse_within("prompt_ms", &host, &image, &compared, side, tolerance).unwrap()
        };
        assert!(within(Side::B, 25.0));
        assert!(!within(Side::B, 15.0));
        assert!(within(Side::A, 0.1), "the better group is never worse");

        let speed = |value| Observation {
            name: "speed".into(),
            value: Value::Number {
                value,
                unit: "ops".into(),
                better: Direction::HigherIsBetter,
            },
        };
        let runs = [
            run_with(1, "quick", Some(true), vec![speed(99.0)]),
            run_with(2, "quick", Some(true), vec![speed(100.0)]),
            run_with(3, "quick", Some(true), vec![speed(101.0)]),
            run_with(4, "slow", Some(true), vec![speed(74.0)]),
            run_with(5, "slow", Some(true), vec![speed(75.0)]),
            run_with(6, "slow", Some(true), vec![speed(76.0)]),
        ];
        let (quick, slow) = (
            group(&runs, "speed", "quick"),
            group(&runs, "speed", "slow"),
        );
        let compared = compare_groups("speed", &quick, &slow).unwrap();
        assert!(not_worse_within("speed", &quick, &slow, &compared, Side::B, 25.0).unwrap());
        assert!(!not_worse_within("speed", &quick, &slow, &compared, Side::B, 24.0).unwrap());

        let runs = [
            run_with(1, "x", Some(true), vec![]),
            run_with(2, "y", Some(false), vec![]),
        ];
        let (x, y) = (group(&runs, COMPLETED, "x"), group(&runs, COMPLETED, "y"));
        let compared = compare_groups(COMPLETED, &x, &y).unwrap();
        assert_eq!(
            not_worse_within(COMPLETED, &x, &y, &compared, Side::B, 10.0),
            Err(SummaryError::NoTolerance(COMPLETED.into()))
        );
    }

    #[test]
    fn check_median_at_most_refuses_mixed_units_and_non_finite_bounds() {
        let sec = Observation {
            name: "prompt_ms".into(),
            value: Value::Number {
                value: 1.0,
                unit: "s".into(),
                better: Direction::LowerIsBetter,
            },
        };
        let runs = [
            run_with(1, "a", Some(true), vec![ms(10.0)]),
            run_with(2, "b", Some(true), vec![sec]),
        ];
        let groups = summarise(&runs, "prompt_ms", Runs::Completed).unwrap();
        assert!(matches!(
            check_median_at_most(&groups, "prompt_ms", &Bound::number(20.0)),
            Err(SummaryError::MixedUnits { ref observation, .. }) if observation == "prompt_ms"
        ));

        let single = summarise(&runs[..1], "prompt_ms", Runs::Completed).unwrap();
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                check_median_at_most(&single, "prompt_ms", &Bound::number(bad)),
                Err(SummaryError::OutOfRange("prompt_ms".into()))
            );
        }
        // Conversion overflow (f64::MAX GiB -> bytes) is refused as OutOfRange.
        let bytes_obs = Observation {
            name: "mem".into(),
            value: Value::Number {
                value: 100.0,
                unit: "bytes".into(),
                better: Direction::LowerIsBetter,
            },
        };
        let mem_groups = summarise(
            &[run_with(1, "g", Some(true), vec![bytes_obs])],
            "mem",
            Runs::All,
        )
        .unwrap();
        assert_eq!(
            check_median_at_most(&mem_groups, "mem", &Bound::in_unit(f64::MAX, "GiB")),
            Err(SummaryError::OutOfRange("mem".into()))
        );
    }

    #[test]
    fn not_worse_within_refuses_nan_infinite_and_negative_tolerance() {
        let runs = [
            run_with(1, "a", Some(true), vec![ms(100.0)]),
            run_with(2, "b", Some(true), vec![ms(100.0)]),
        ];
        let groups = summarise(&runs, "prompt_ms", Runs::Completed).unwrap();
        let compared = compare_groups("prompt_ms", &groups[0], &groups[1]).unwrap();
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.001, -5.0] {
            assert_eq!(
                not_worse_within("prompt_ms", &groups[0], &groups[1], &compared, Side::B, bad),
                Err(SummaryError::OutOfRange("prompt_ms".into()))
            );
        }
    }

    #[test]
    fn one_value_treats_signed_zeros_as_equal_and_scales_with_distinct_values() {
        let zeros = [
            run_with(1, "g", Some(true), vec![ms(0.0)]),
            run_with(2, "g", Some(true), vec![ms(-0.0)]),
        ];
        let check = check_one_value(&zeros, "prompt_ms", Runs::Completed);
        assert_eq!((check.runs, check.values, check.met), (2, 1, true));

        let many: Vec<Run> = (0..500)
            .map(|i| run_with(i, "g", Some(true), vec![ms(i as f64)]))
            .collect();
        let check = check_one_value(&many, "prompt_ms", Runs::Completed);
        assert_eq!((check.runs, check.values, check.met), (500, 500, false));
    }
}
