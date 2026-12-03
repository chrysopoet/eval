//! Summaries and comparisons. A group's spread, not a single number, says how much a result varies.

use std::collections::BTreeMap;

use crate::domain::{Direction, Run, Value};
use crate::error::SummaryError;

/// The count, minimum, median and maximum of a group's values.
#[derive(Debug, Clone, PartialEq)]
pub struct Spread {
    /// How many numbers there are.
    pub count: usize,
    /// The smallest number.
    pub min: f64,
    /// The middle number, or the mean of the two middle ones.
    pub median: f64,
    /// The largest number.
    pub max: f64,
}

/// The spread of finite values, or `None` when there are none.
pub fn spread(values: &[f64]) -> Option<Spread> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    let median = if n % 2 == 1 {
        sorted[n / 2]
    } else {
        // Halved first, so two numbers near the largest a float holds do not overflow.
        sorted[n / 2 - 1] / 2.0 + sorted[n / 2] / 2.0
    };
    Some(Spread {
        count: n,
        min: sorted[0],
        median,
        max: sorted[n - 1],
    })
}

/// `b` against `a`: the difference of medians, and whether the spreads overlap. Overlapping spreads
/// mean the difference is within the noise.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    /// The median of `b` minus the median of `a`.
    pub difference: f64,
    /// Whether the ranges of the two groups overlap, so the difference may be noise.
    pub within_spread: bool,
}

/// Compares `b` against `a`, the baseline.
pub fn compare(a: &Spread, b: &Spread) -> Comparison {
    Comparison {
        difference: b.median - a.median,
        within_spread: a.min <= b.max && b.min <= a.max,
    }
}

/// A side of a comparison: `A` is the baseline, `B` the group compared with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The first group, the baseline.
    A,
    /// The second group.
    B,
}

/// The better side of a comparison: only when the spreads do not overlap and the observation has a
/// direction. Otherwise the difference may be noise, or "better" has no meaning.
pub fn better(comparison: &Comparison, direction: Direction) -> Option<Side> {
    if comparison.within_spread || comparison.difference == 0.0 {
        return None;
    }
    let b_is_higher = comparison.difference > 0.0;
    match direction {
        Direction::NoPreference => None,
        Direction::HigherIsBetter => Some(if b_is_higher { Side::B } else { Side::A }),
        Direction::LowerIsBetter => Some(if b_is_higher { Side::A } else { Side::B }),
    }
}

/// Compares two groups' numbers. They must have the same unit and direction: comparing milliseconds
/// with seconds would give a wrong answer, not a failure.
pub fn compare_numbers(
    observation: &str,
    a: &NumberSummary,
    b: &NumberSummary,
) -> Result<Comparison, SummaryError> {
    if a.unit != b.unit || a.better != b.better {
        return Err(SummaryError::MixedUnits(observation.to_string()));
    }
    let comparison = compare(&a.spread, &b.spread);
    // Two groups so far apart that the difference is not a number: refused, not printed as null.
    if !comparison.difference.is_finite() {
        return Err(SummaryError::OutOfRange(observation.to_string()));
    }
    Ok(comparison)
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
}

#[derive(Debug, Clone, PartialEq)]
/// The flags of one observation in a group.
pub struct FlagSummary {
    /// How many are true.
    pub passed: usize,
    /// How many there are.
    pub total: usize,
}

/// One group's summary of one observation.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupSummary {
    /// The group's name, or `run N` for a run that has no group.
    pub key: String,
    /// How many runs are in the group.
    pub runs: usize,
    /// The numbers, when the observation is a number.
    pub number: Option<NumberSummary>,
    /// The flags, when the observation is a flag.
    pub flags: Option<FlagSummary>,
}

/// Summarises one observation of the given runs, one line per group. Runs that do not carry the
/// observation are skipped. Mixed units or kinds in one group are an error, not a guess.
pub fn summarise(runs: &[Run], observation: &str) -> Result<Vec<GroupSummary>, SummaryError> {
    let mut groups: BTreeMap<String, Vec<&Run>> = BTreeMap::new();
    for run in runs {
        let key = run
            .data
            .group
            .clone()
            .unwrap_or_else(|| format!("run {}", run.id.0));
        groups.entry(key).or_default().push(run);
    }

    let mut summaries = Vec::new();
    for (key, members) in groups {
        let mut values = Vec::new();
        let mut unit_and_direction: Option<(String, Direction)> = None;
        let (mut passed, mut total) = (0, 0);
        let mut present = false;

        for run in &members {
            for observed in run
                .data
                .observations
                .iter()
                .filter(|o| o.name == observation)
            {
                present = true;
                match &observed.value {
                    Value::Number {
                        value,
                        unit,
                        better,
                    } => {
                        match &unit_and_direction {
                            None => unit_and_direction = Some((unit.clone(), *better)),
                            Some((u, b)) if u == unit && b == better => {}
                            Some(_) => {
                                return Err(SummaryError::MixedUnits(observation.to_string()))
                            }
                        }
                        values.push(*value);
                    }
                    Value::Flag(flag) => {
                        total += 1;
                        if *flag {
                            passed += 1;
                        }
                    }
                    Value::Text(_) | Value::Predicted { .. } => {}
                }
            }
        }

        if !values.is_empty() && total > 0 {
            return Err(SummaryError::MixedKinds(observation.to_string()));
        }
        if !present {
            continue;
        }
        let number = match unit_and_direction {
            Some((unit, better)) => spread(&values).map(|spread| NumberSummary {
                unit,
                better,
                spread,
            }),
            None => None,
        };
        let flags = (total > 0).then_some(FlagSummary { passed, total });
        if number.is_none() && flags.is_none() {
            continue;
        }
        summaries.push(GroupSummary {
            key,
            runs: members.len(),
            number,
            flags,
        });
    }
    Ok(summaries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Observation, RunData, RunId};

    #[test]
    fn spread_of_an_odd_count_takes_the_middle_value() {
        let s = spread(&[3.0, 1.0, 2.0]).unwrap();
        assert_eq!((s.count, s.min, s.median, s.max), (3, 1.0, 2.0, 3.0));
    }

    #[test]
    fn spread_of_an_even_count_averages_the_middle_pair() {
        let s = spread(&[4.0, 1.0, 2.0, 3.0]).unwrap();
        assert_eq!((s.min, s.median, s.max), (1.0, 2.5, 4.0));
    }

    #[test]
    fn spread_of_nothing_is_none() {
        assert_eq!(spread(&[]), None);
    }

    /// Found by a property test: the middle two of these overflowed to -inf when they were added.
    #[test]
    fn the_median_of_numbers_near_the_largest_float_is_a_number() {
        let big = f64::MAX;
        let s = spread(&[-big, 0.0, -big, 0.0, -big, 0.0]).unwrap();
        assert_eq!((s.min, s.max), (-big, 0.0));
        assert_eq!(s.median, -big / 2.0);
        assert_eq!(spread(&[big, big]).unwrap().median, big);
    }

    #[test]
    fn groups_so_far_apart_that_their_difference_is_not_a_number_are_refused() {
        let group = |value: f64| NumberSummary {
            unit: "ms".into(),
            better: Direction::LowerIsBetter,
            spread: spread(&[value]).unwrap(),
        };
        let error = compare_numbers("t", &group(-f64::MAX), &group(f64::MAX)).unwrap_err();
        assert_eq!(error, SummaryError::OutOfRange("t".into()));
        assert!(compare_numbers("t", &group(-1.0), &group(1.0)).is_ok());
    }

    #[test]
    fn overlapping_spreads_are_within_the_noise() {
        let a = spread(&[1.0, 2.0, 3.0]).unwrap();
        let b = spread(&[2.5, 3.5, 4.5]).unwrap();
        let c = compare(&a, &b);
        assert!(c.within_spread);
        assert_eq!(c.difference, 1.5);
    }

    #[test]
    fn separated_spreads_are_not_within_the_noise() {
        let a = spread(&[1.0, 2.0, 3.0]).unwrap();
        let b = spread(&[10.0, 11.0, 12.0]).unwrap();
        assert!(!compare(&a, &b).within_spread);
    }

    /// A deterministic pseudo-random sequence, so the property test is repeatable.
    fn sequence(seed: u64, len: usize) -> Vec<f64> {
        let mut state = seed;
        (0..len)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((state >> 33) % 10_000) as f64 / 100.0 - 50.0
            })
            .collect()
    }

    #[test]
    fn spread_is_ordered_and_counts_every_value() {
        for seed in 0..200 {
            let values = sequence(seed, 1 + (seed as usize % 25));
            let s = spread(&values).unwrap();
            assert_eq!(s.count, values.len());
            assert!(s.min <= s.median && s.median <= s.max, "seed {seed}");
            assert!(
                values.iter().all(|v| *v >= s.min && *v <= s.max),
                "seed {seed}"
            );
        }
    }

    #[test]
    fn comparison_of_a_group_with_itself_is_within_the_noise() {
        for seed in 0..50 {
            let s = spread(&sequence(seed, 5)).unwrap();
            let c = compare(&s, &s);
            assert!(c.within_spread);
            assert_eq!(c.difference, 0.0);
        }
    }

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

    #[test]
    fn summarise_groups_runs_and_skips_other_observations() {
        let runs = vec![
            timed(1, "g1", 1.0),
            timed(2, "g1", 3.0),
            timed(3, "g2", 10.0),
        ];
        let groups = summarise(&runs, "prompt_ms").unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].key, "g1");
        assert_eq!(groups[0].runs, 2);
        assert_eq!(groups[0].number.as_ref().unwrap().spread.median, 2.0);
        assert!(summarise(&runs, "missing").unwrap().is_empty());
    }

    #[test]
    fn summarise_refuses_mixed_units() {
        let mut other = timed(2, "g1", 2.0);
        if let Value::Number { unit, .. } = &mut other.data.observations[0].value {
            *unit = "s".into();
        }
        let runs = vec![timed(1, "g1", 1.0), other];
        assert_eq!(
            summarise(&runs, "prompt_ms"),
            Err(SummaryError::MixedUnits("prompt_ms".into()))
        );
    }

    fn spread_of(values: &[f64]) -> Spread {
        spread(values).unwrap()
    }

    #[test]
    fn the_better_side_follows_the_direction() {
        let low = spread_of(&[1.0, 2.0, 3.0]);
        let high = spread_of(&[10.0, 11.0, 12.0]);
        let up = compare(&low, &high);
        assert_eq!(better(&up, Direction::LowerIsBetter), Some(Side::A));
        assert_eq!(better(&up, Direction::HigherIsBetter), Some(Side::B));
        let down = compare(&high, &low);
        assert_eq!(better(&down, Direction::LowerIsBetter), Some(Side::B));
        assert_eq!(better(&down, Direction::HigherIsBetter), Some(Side::A));
    }

    #[test]
    fn nothing_is_better_within_the_noise_or_without_a_direction() {
        let a = spread_of(&[1.0, 2.0, 3.0]);
        let overlapping = compare(&a, &spread_of(&[2.5, 3.5, 4.5]));
        assert_eq!(better(&overlapping, Direction::LowerIsBetter), None);
        let apart = compare(&a, &spread_of(&[10.0, 11.0, 12.0]));
        assert_eq!(better(&apart, Direction::NoPreference), None);
    }

    fn numbers(unit: &str, better: Direction, values: &[f64]) -> NumberSummary {
        NumberSummary {
            unit: unit.into(),
            better,
            spread: spread_of(values),
        }
    }

    #[test]
    fn groups_with_different_units_or_directions_are_not_compared() {
        let ms = numbers("ms", Direction::LowerIsBetter, &[1.0]);
        let s = numbers("s", Direction::LowerIsBetter, &[1.0]);
        let ms_up = numbers("ms", Direction::HigherIsBetter, &[1.0]);
        assert_eq!(
            compare_numbers("t", &ms, &s),
            Err(SummaryError::MixedUnits("t".into()))
        );
        assert_eq!(
            compare_numbers("t", &ms, &ms_up),
            Err(SummaryError::MixedUnits("t".into()))
        );
        assert!(compare_numbers("t", &ms, &ms).is_ok());
    }

    #[test]
    fn summarise_refuses_numbers_and_flags_in_one_group() {
        let mut flag = timed(2, "g1", 0.0);
        flag.data.observations[0].value = Value::Flag(true);
        let runs = vec![timed(1, "g1", 1.0), flag];
        assert_eq!(
            summarise(&runs, "prompt_ms"),
            Err(SummaryError::MixedKinds("prompt_ms".into()))
        );
    }
}
