//! Properties of the core's validators and summaries, over generated values. Each property holds for
//! every value the generator makes, including the extremes. The values are the same on every run.

use ledgerbook::domain::{check_name, Direction, Observation, Run, RunId, Value, MAX_NAME_LEN};
use ledgerbook::error::{SummaryError, ValidationError};
use ledgerbook::summary::{compare, rank_test, spread, summarise, Runs};
use ledgerbook_testkit::generate::{finite, valid_run};
use ledgerbook_testkit::number_run;
use ledgerbook_testkit::property;
use ledgerbook_testkit::proptest;
use ledgerbook_testkit::proptest::prelude::*;

#[test]
fn a_name_is_valid_exactly_when_it_is_1_to_128_ascii_letters_digits_and_the_three_marks() {
    property(
        prop_oneof!["[A-Za-z0-9_.-]{0,140}", "[ -~]{0,8}", any::<String>()],
        |text| {
            let expected = !text.is_empty()
                && text.len() <= MAX_NAME_LEN
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b));
            prop_assert_eq!(check_name(&text).is_ok(), expected, "{:?}", text);
            Ok(())
        },
    );
}

#[test]
fn a_run_that_follows_the_rules_is_valid() {
    property(valid_run(), |run| {
        prop_assert_eq!(run.validate(), Ok(()));
        Ok(())
    });
}

#[test]
fn a_repeated_observation_name_makes_a_valid_run_invalid() {
    property(valid_run(), |mut run| {
        let first = run.observations[0].clone();
        run.observations.push(first.clone());
        prop_assert_eq!(
            run.validate(),
            Err(ValidationError::DuplicateObservation(first.name))
        );
        Ok(())
    });
}

#[test]
fn a_number_that_is_not_finite_makes_a_valid_run_invalid() {
    property(
        (
            valid_run(),
            prop_oneof![Just(f64::NAN), Just(f64::INFINITY), Just(f64::NEG_INFINITY)],
        ),
        |(mut run, bad)| {
            run.observations.push(Observation {
                name: "not-finite-one".to_string(),
                value: Value::Number {
                    value: bad,
                    unit: "ms".into(),
                    better: Direction::NoPreference,
                },
            });
            prop_assert_eq!(
                run.validate(),
                Err(ValidationError::NonFiniteNumber("not-finite-one".into()))
            );
            Ok(())
        },
    );
}

#[test]
fn a_blank_unit_makes_a_valid_run_invalid() {
    property((valid_run(), "[ \t]{0,4}"), |(mut run, blank)| {
        run.observations.push(Observation {
            name: "no-unit-one".to_string(),
            value: Value::Number {
                value: 1.0,
                unit: blank,
                better: Direction::NoPreference,
            },
        });
        prop_assert_eq!(
            run.validate(),
            Err(ValidationError::MissingUnit("no-unit-one".into()))
        );
        Ok(())
    });
}

#[test]
fn the_spread_of_numbers_is_ordered_counts_them_and_does_not_depend_on_their_order() {
    property(proptest::collection::vec(finite(), 1..40), |values| {
        let s = spread(&values).expect("there are numbers");
        let min = values.iter().copied().fold(f64::INFINITY, f64::min);
        let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        prop_assert_eq!(s.count, values.len());
        prop_assert_eq!((s.min, s.max), (min, max));
        prop_assert!(s.min <= s.median && s.median <= s.max, "{:?}", s);
        prop_assert!(
            s.median.is_finite(),
            "the median of finite numbers is finite: {:?}",
            s
        );
        let mut reversed = values.clone();
        reversed.reverse();
        prop_assert_eq!(spread(&reversed), Some(s));
        Ok(())
    });
}

#[test]
fn the_spread_of_nothing_is_nothing() {
    assert!(spread(&[]).is_none());
}

#[test]
fn comparing_two_groups_is_antisymmetric_and_a_group_is_within_its_own_noise() {
    let groups = || proptest::collection::vec(finite(), 1..20);
    property((groups(), groups()), |(a, b)| {
        let (ab, ba) = (compare(&a, &b).unwrap(), compare(&b, &a).unwrap());
        prop_assert_eq!(ab.within_spread, ba.within_spread);
        prop_assert_eq!(ab.p_value, ba.p_value);
        prop_assert_eq!(ab.difference, -ba.difference);
        let same = compare(&a, &a).unwrap();
        prop_assert!(same.within_spread);
        prop_assert_eq!(same.p_value, 1.0);
        prop_assert_eq!(same.difference, 0.0);
        Ok(())
    });
}

#[test]
fn the_errors_of_predictions_are_never_negative_and_bound_the_signed_errors() {
    property(
        proptest::collection::vec((finite(), finite()), 1..12),
        |pairs| {
            let runs: Vec<Run> = pairs
                .iter()
                .enumerate()
                .map(|(index, (predicted, measured))| {
                    let mut data = number_run("m", Some("g"), 0.0);
                    data.observations = vec![Observation {
                        name: "memory".into(),
                        value: Value::Predicted {
                            predicted: *predicted,
                            measured: *measured,
                            unit: "GB".into(),
                        },
                    }];
                    Run {
                        id: RunId(index as i64),
                        data,
                    }
                })
                .collect();
            match summarise(&runs, "memory", Runs::Completed) {
                Ok(groups) => {
                    prop_assert!(pairs.iter().all(|(predicted, _)| *predicted != 0.0));
                    let predicted = groups[0].predicted.as_ref().unwrap();
                    prop_assert_eq!(predicted.error.count, pairs.len());
                    prop_assert!(predicted.error.min >= 0.0);
                    prop_assert!(predicted.signed_error.min >= -predicted.error.max);
                    prop_assert!(predicted.signed_error.max <= predicted.error.max);
                }
                Err(SummaryError::ZeroPrediction(_) | SummaryError::OutOfRange(_)) => {}
                Err(other) => prop_assert!(false, "unexpected error {other:?}"),
            }
            Ok(())
        },
    );
}

#[test]
fn the_rank_test_gives_a_chance_that_does_not_depend_on_the_order_of_the_numbers() {
    let groups = || proptest::collection::vec(finite(), 1..16);
    property((groups(), groups()), |(a, b)| {
        let p = rank_test(&a, &b);
        prop_assert!((0.0..=1.0).contains(&p), "{p}");
        let (mut reversed_a, mut reversed_b) = (a.clone(), b.clone());
        reversed_a.reverse();
        reversed_b.reverse();
        prop_assert_eq!(p, rank_test(&reversed_a, &reversed_b));
        prop_assert_eq!(p, rank_test(&b, &a));
        Ok(())
    });
}

#[test]
fn a_clear_shift_of_many_numbers_is_beyond_the_noise_and_the_same_numbers_are_not() {
    property(proptest::collection::vec(0.0..1000.0f64, 12..20), |a| {
        let shifted: Vec<f64> = a.iter().map(|v| v + 10_000.0).collect();
        prop_assert!(rank_test(&a, &shifted) < 0.001);
        prop_assert_eq!(rank_test(&a, &a), 1.0);
        Ok(())
    });
}
