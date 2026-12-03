//! Summaries and comparisons. A group's spread, not a single number, says how much a result varies.

use std::collections::BTreeMap;

use crate::domain::{Direction, Run, Value};
use crate::error::SummaryError;

/// The count, minimum, median and maximum of a group's values.
#[derive(Debug, Clone, PartialEq)]
pub struct Spread {
    pub count: usize,
    pub min: f64,
    pub median: f64,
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
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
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
    pub difference: f64,
    pub within_spread: bool,
}

pub fn compare(a: &Spread, b: &Spread) -> Comparison {
    Comparison {
        difference: b.median - a.median,
        within_spread: a.min <= b.max && b.min <= a.max,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NumberSummary {
    pub unit: String,
    pub better: Direction,
    pub spread: Spread,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FlagSummary {
    pub passed: usize,
    pub total: usize,
}

/// One group's summary of one observation.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupSummary {
    /// The group's name, or `run N` for a run that has no group.
    pub key: String,
    pub runs: usize,
    pub number: Option<NumberSummary>,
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
