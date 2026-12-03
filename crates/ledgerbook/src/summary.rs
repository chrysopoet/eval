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

/// The errors of one observation's predictions in a group, in percent of the predicted numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct PredictedSummary {
    /// The unit that all the predicted and measured numbers share.
    pub unit: String,
    /// The spread of `|measured - predicted| / |predicted| * 100`. Lower is better.
    pub error: Spread,
    /// The spread of `(measured - predicted) / |predicted| * 100`: positive when the measured
    /// number is higher than the predicted one. It has no better direction.
    pub signed_error: Spread,
}

/// The error and the signed error of one prediction, in percent of the predicted number. A
/// prediction of 0 has no relative error, and an error too large to be a number is out of range.
fn prediction_errors(
    observation: &str,
    predicted: f64,
    measured: f64,
) -> Result<(f64, f64), SummaryError> {
    if predicted == 0.0 {
        return Err(SummaryError::ZeroPrediction(observation.to_string()));
    }
    let signed = (measured - predicted) / predicted.abs() * 100.0;
    if !signed.is_finite() {
        return Err(SummaryError::OutOfRange(observation.to_string()));
    }
    Ok((signed.abs(), signed))
}

/// Compares the errors of two groups' predictions: the difference of the medians of the errors and
/// whether their spreads overlap, and the difference of the medians of the signed errors. The units
/// must be the same.
pub fn compare_predicted(
    observation: &str,
    a: &PredictedSummary,
    b: &PredictedSummary,
) -> Result<(Comparison, f64), SummaryError> {
    if a.unit != b.unit {
        return Err(SummaryError::MixedUnits(observation.to_string()));
    }
    let comparison = compare(&a.error, &b.error);
    let signed_difference = b.signed_error.median - a.signed_error.median;
    if !comparison.difference.is_finite() || !signed_difference.is_finite() {
        return Err(SummaryError::OutOfRange(observation.to_string()));
    }
    Ok((comparison, signed_difference))
}

/// How two groups compare, whichever kind their observation is.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupComparison {
    /// The difference of the medians (of the errors, for predictions) and the overlap of spreads.
    pub comparison: Comparison,
    /// The better group, when the spreads do not overlap and the observation has a direction.
    pub better: Option<Side>,
    /// For predictions only: the difference of the medians of the signed errors.
    pub signed_difference: Option<f64>,
}

/// Compares two groups of one observation: numbers with numbers, predictions with predictions.
/// Any other pair, such as numbers with predictions or a group of flags, is an error.
pub fn compare_groups(
    observation: &str,
    a: &GroupSummary,
    b: &GroupSummary,
) -> Result<GroupComparison, SummaryError> {
    match (&a.number, &b.number, &a.predicted, &b.predicted) {
        (Some(number_a), Some(number_b), None, None) => {
            let comparison = compare_numbers(observation, number_a, number_b)?;
            let better = better(&comparison, number_a.better);
            Ok(GroupComparison {
                comparison,
                better,
                signed_difference: None,
            })
        }
        (None, None, Some(predicted_a), Some(predicted_b)) => {
            let (comparison, signed_difference) =
                compare_predicted(observation, predicted_a, predicted_b)?;
            let better = better(&comparison, Direction::LowerIsBetter);
            Ok(GroupComparison {
                comparison,
                better,
                signed_difference: Some(signed_difference),
            })
        }
        _ => Err(SummaryError::MixedKinds(observation.to_string())),
    }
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
    /// The errors of the predictions, when the observation is a predicted value.
    pub predicted: Option<PredictedSummary>,
}

/// Summarises one observation of the given runs, one line per group. Runs that do not carry the
/// observation, and text, are skipped. Mixed units or kinds in one group are an error, not a guess.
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
        let mut errors = Vec::new();
        let mut signed_errors = Vec::new();
        let mut predicted_unit: Option<String> = None;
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
                    Value::Predicted {
                        predicted,
                        measured,
                        unit,
                    } => {
                        match &predicted_unit {
                            None => predicted_unit = Some(unit.clone()),
                            Some(u) if u == unit => {}
                            Some(_) => {
                                return Err(SummaryError::MixedUnits(observation.to_string()))
                            }
                        }
                        let (error, signed) =
                            prediction_errors(observation, *predicted, *measured)?;
                        errors.push(error);
                        signed_errors.push(signed);
                    }
                    Value::Text(_) => {}
                }
            }
        }

        let kinds = [!values.is_empty(), total > 0, !errors.is_empty()];
        if kinds.iter().filter(|present| **present).count() > 1 {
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
        let predicted = match (predicted_unit, spread(&errors), spread(&signed_errors)) {
            (Some(unit), Some(error), Some(signed_error)) => Some(PredictedSummary {
                unit,
                error,
                signed_error,
            }),
            _ => None,
        };
        if number.is_none() && flags.is_none() && predicted.is_none() {
            continue;
        }
        summaries.push(GroupSummary {
            key,
            runs: members.len(),
            number,
            flags,
            predicted,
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

    #[test]
    fn the_error_is_in_percent_of_the_predicted_number_and_the_signed_error_keeps_its_sign() {
        assert_eq!(prediction_errors("m", 100.0, 105.0), Ok((5.0, 5.0)));
        assert_eq!(prediction_errors("m", 100.0, 95.0), Ok((5.0, -5.0)));
        // A negative prediction is measured against its size, so a higher number is still positive.
        assert_eq!(prediction_errors("m", -100.0, -90.0), Ok((10.0, 10.0)));
        assert_eq!(prediction_errors("m", 8.0, 8.0), Ok((0.0, 0.0)));
    }

    #[test]
    fn a_prediction_of_zero_has_its_own_error() {
        assert_eq!(
            prediction_errors("memory", 0.0, 1.0),
            Err(SummaryError::ZeroPrediction("memory".into()))
        );
        assert_eq!(
            prediction_errors("memory", -0.0, 0.0),
            Err(SummaryError::ZeroPrediction("memory".into()))
        );
    }

    #[test]
    fn an_error_too_large_to_be_a_number_is_out_of_range() {
        assert_eq!(
            prediction_errors("memory", 1e-300, f64::MAX),
            Err(SummaryError::OutOfRange("memory".into()))
        );
        assert_eq!(
            prediction_errors("memory", -f64::MAX, f64::MAX),
            Err(SummaryError::OutOfRange("memory".into()))
        );
    }

    #[test]
    fn summarise_gives_the_spread_of_the_error_and_of_the_signed_error() {
        let runs = vec![
            predicted_run(1, "g", 100.0, 101.0, "GB"),
            predicted_run(2, "g", 100.0, 96.0, "GB"),
            predicted_run(3, "g", 100.0, 100.0, "GB"),
        ];
        let groups = summarise(&runs, "memory").unwrap();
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
        assert_eq!(
            summarise(&runs, "memory"),
            Err(SummaryError::MixedUnits("memory".into()))
        );
        let runs = vec![predicted_run(1, "g", 0.0, 1.0, "GB")];
        assert_eq!(
            summarise(&runs, "memory"),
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
        assert_eq!(
            summarise(&[with_number], "memory"),
            Err(SummaryError::MixedKinds("memory".into()))
        );
        let mut with_flag = predicted_run(1, "g", 100.0, 101.0, "GB");
        with_flag.data.observations.push(Observation {
            name: "memory".into(),
            value: Value::Flag(true),
        });
        assert_eq!(
            summarise(&[with_flag], "memory"),
            Err(SummaryError::MixedKinds("memory".into()))
        );
    }

    #[test]
    fn text_observations_stay_skipped() {
        let mut run = timed(1, "g", 1.0);
        run.data.observations = vec![Observation {
            name: "note".into(),
            value: Value::Text("hello".into()),
        }];
        assert!(summarise(&[run], "note").unwrap().is_empty());
    }

    fn predicted_group(runs: &[Run]) -> GroupSummary {
        summarise(runs, "memory").unwrap().remove(0)
    }

    #[test]
    fn separated_errors_name_the_group_with_the_lower_error_and_the_signed_difference() {
        let a = predicted_group(&[
            predicted_run(1, "old", 100.0, 80.0, "GB"),
            predicted_run(2, "old", 100.0, 82.0, "GB"),
        ]);
        let b = predicted_group(&[
            predicted_run(3, "new", 100.0, 101.0, "GB"),
            predicted_run(4, "new", 100.0, 102.0, "GB"),
        ]);
        let compared = compare_groups("memory", &a, &b).unwrap();
        assert!(!compared.comparison.within_spread);
        assert_eq!(compared.better, Some(Side::B));
        assert_eq!(compared.comparison.difference, 1.5 - 19.0);
        assert_eq!(compared.signed_difference, Some(1.5 - -19.0));
    }

    #[test]
    fn overlapping_errors_have_no_better_group() {
        let a = predicted_group(&[
            predicted_run(1, "a", 100.0, 101.0, "GB"),
            predicted_run(2, "a", 100.0, 104.0, "GB"),
        ]);
        let b = predicted_group(&[
            predicted_run(3, "b", 100.0, 103.0, "GB"),
            predicted_run(4, "b", 100.0, 106.0, "GB"),
        ]);
        let compared = compare_groups("memory", &a, &b).unwrap();
        assert!(compared.comparison.within_spread);
        assert_eq!(compared.better, None);
    }

    #[test]
    fn groups_of_predictions_with_different_units_are_not_compared() {
        let a = predicted_group(&[predicted_run(1, "a", 100.0, 101.0, "GB")]);
        let b = predicted_group(&[predicted_run(2, "b", 100.0, 101.0, "MB")]);
        assert_eq!(
            compare_groups("memory", &a, &b),
            Err(SummaryError::MixedUnits("memory".into()))
        );
    }

    #[test]
    fn a_group_of_predictions_is_not_compared_with_numbers() {
        let a = predicted_group(&[predicted_run(1, "a", 100.0, 101.0, "GB")]);
        let numbers = summarise(&[timed(2, "b", 1.0)], "prompt_ms")
            .unwrap()
            .remove(0);
        assert_eq!(
            compare_groups("memory", &a, &numbers),
            Err(SummaryError::MixedKinds("memory".into()))
        );
    }

    #[test]
    fn numbers_compare_as_before_and_have_no_signed_difference() {
        let a = summarise(&[timed(1, "a", 1.0), timed(2, "a", 2.0)], "prompt_ms")
            .unwrap()
            .remove(0);
        let b = summarise(&[timed(3, "b", 10.0), timed(4, "b", 11.0)], "prompt_ms")
            .unwrap()
            .remove(0);
        let compared = compare_groups("prompt_ms", &a, &b).unwrap();
        assert_eq!(compared.better, Some(Side::A));
        assert_eq!(compared.signed_difference, None);
    }
}
