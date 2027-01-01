#[cfg(test)]
mod suite {
    use crate::domain::{Direction, Observation, Run, RunData, RunId, Value};
    use crate::error::SummaryError;
    use crate::summary::stats::rank::{rank_test_within, EXACT_WORK};
    use crate::summary::stats::{
        better, compare, compare_flags, compare_groups, compare_numbers, fisher_exact,
        prediction_errors, rank_test, spread, Comparison, FlagComparison, GroupComparison, Side,
        Spread, SpreadComparison, SIGNIFICANCE,
    };
    use crate::summary::{summarise, FlagSummary, GroupSummary, NumberSummary, Runs};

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

    fn predicted_group(runs: &[Run]) -> GroupSummary {
        summarise(runs, "memory", Runs::Completed)
            .unwrap()
            .remove(0)
    }

    fn by_spread(compared: GroupComparison) -> SpreadComparison {
        match compared {
            GroupComparison::Spread(spread) => spread,
            other => panic!("not compared by spread: {other:?}"),
        }
    }

    fn by_flags(compared: GroupComparison) -> FlagComparison {
        match compared {
            GroupComparison::Flags(flags) => flags,
            other => panic!("not compared by flags: {other:?}"),
        }
    }

    fn flags_of(group: &str, trues: usize, total: usize) -> GroupSummary {
        let runs: Vec<Run> = (0..total)
            .map(|i| flag(i as i64, group, i < trues))
            .collect();
        summarise(&runs, "ok", Runs::All).unwrap().remove(0)
    }

    fn spread_of(values: &[f64]) -> Spread {
        spread(values).unwrap()
    }

    fn numbers(unit: &str, better: Direction, values: &[f64]) -> NumberSummary {
        NumberSummary {
            unit: unit.into(),
            better,
            spread: spread_of(values),
            values: values.to_vec(),
        }
    }

    #[test]
    fn the_verdict_names_the_better_side_or_the_larger_share_and_otherwise_none() {
        let spread_of = |better: Option<Side>| {
            GroupComparison::Spread(SpreadComparison {
                comparison: Comparison {
                    difference: 1.0,
                    p_value: 0.5,
                    within_spread: better.is_none(),
                },
                better,
                signed_difference: None,
            })
        };
        assert_eq!(spread_of(Some(Side::A)).favoured(), Some(Side::A));
        assert_eq!(spread_of(Some(Side::B)).favoured(), Some(Side::B));
        assert_eq!(spread_of(None).favoured(), None, "within the noise");
        assert!(spread_of(Some(Side::A)).not_worse(Side::A));
        assert!(!spread_of(Some(Side::A)).not_worse(Side::B));
        assert!(spread_of(None).not_worse(Side::A) && spread_of(None).not_worse(Side::B));
        let flags = |larger: Option<Side>| {
            let summary = || FlagSummary {
                completed: 1,
                total: 2,
            };
            GroupComparison::Flags(FlagComparison {
                a: summary(),
                b: summary(),
                rate_a: 50.0,
                rate_b: 50.0,
                difference: 0.0,
                p_value: 1.0,
                larger,
            })
        };
        assert_eq!(flags(Some(Side::B)).favoured(), Some(Side::B));
        assert_eq!(flags(None).favoured(), None);
    }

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
            values: vec![value],
        };
        let error = compare_numbers("t", &group(-f64::MAX), &group(f64::MAX)).unwrap_err();
        assert_eq!(error, SummaryError::OutOfRange("t".into()));
        assert!(compare_numbers("t", &group(-1.0), &group(1.0)).is_ok());
    }

    #[test]
    fn the_rank_test_matches_counts_worked_out_by_hand() {
        assert!((rank_test(&[1.0, 3.0, 5.0], &[2.0, 4.0, 6.0]) - 0.7).abs() < 1e-12);
        assert!((rank_test(&[1.0, 2.0, 3.0], &[4.0, 5.0, 6.0]) - 0.1).abs() < 1e-12);
        let p = rank_test(&[1.0, 2.0, 3.0, 4.0], &[5.0, 6.0, 7.0, 8.0]);
        assert!((p - 2.0 / 70.0).abs() < 1e-12, "{p}");
        assert!((rank_test(&[1.0, 2.0], &[2.0, 3.0]) - 4.0 / 6.0).abs() < 1e-12);
        assert_eq!(rank_test(&[1.0, 1.0, 1.0], &[1.0, 1.0]), 1.0);
        assert_eq!(rank_test(&[2.0], &[2.0]), 1.0);
    }

    #[test]
    fn the_normal_approximation_agrees_with_the_exact_count_for_groups_of_fifty() {
        for seed in 0..4 {
            let a = sequence(seed, 50);
            let b: Vec<f64> = sequence(seed + 1000, 50)
                .iter()
                .map(|v| v + seed as f64 * 0.5)
                .collect();
            let exact = rank_test_within(&a, &b, usize::MAX);
            let approximate = rank_test_within(&a, &b, 0);
            assert!((exact - approximate).abs() < 0.01, "{exact} {approximate}");
        }
    }

    #[test]
    fn the_rank_test_is_exact_up_to_fifty_against_fifty() {
        let (n, m) = (100usize, 50usize);
        assert!(m * n * (n * (n + 1)) <= EXACT_WORK);
    }

    #[test]
    fn a_gain_of_six_percent_over_fifty_runs_overlapping_in_range_is_beyond_the_noise() {
        let a: Vec<f64> = sequence(1, 50).iter().map(|v| 100.0 + v / 5.0).collect();
        let b: Vec<f64> = sequence(2, 50).iter().map(|v| 94.0 + v / 5.0).collect();
        let c = compare(&a, &b).unwrap();
        let (a_min, b_max) = (
            a.iter().copied().fold(f64::MAX, f64::min),
            b.iter().copied().fold(f64::MIN, f64::max),
        );
        assert!(a_min <= b_max, "the ranges overlap");
        assert!(c.p_value < 0.001, "{}", c.p_value);
        assert!(!c.within_spread);
        assert_eq!(better(&c, Direction::LowerIsBetter), Some(Side::B));
    }

    #[test]
    fn groups_of_three_that_the_rank_test_cannot_tell_apart_keep_the_verdict_of_their_ranges() {
        let c = compare(&[1.0, 2.0, 3.0], &[10.0, 11.0, 12.0]).unwrap();
        assert!((c.p_value - 0.1).abs() < 1e-12);
        assert!(!c.within_spread, "the ranges do not overlap");
    }

    #[test]
    fn overlapping_spreads_are_within_the_noise() {
        let c = compare(&[1.0, 2.0, 3.0], &[2.5, 3.5, 4.5]).unwrap();
        assert!(c.within_spread);
        assert_eq!(c.difference, 1.5);
    }

    #[test]
    fn separated_spreads_are_not_within_the_noise() {
        assert!(
            !compare(&[1.0, 2.0, 3.0], &[10.0, 11.0, 12.0])
                .unwrap()
                .within_spread
        );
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
            let s = sequence(seed, 5);
            let c = compare(&s, &s).unwrap();
            assert!(c.within_spread);
            assert_eq!(c.difference, 0.0);
        }
    }

    #[test]
    fn the_better_side_follows_the_direction() {
        let low = [1.0, 2.0, 3.0];
        let high = [10.0, 11.0, 12.0];
        let up = compare(&low, &high).unwrap();
        assert_eq!(better(&up, Direction::LowerIsBetter), Some(Side::A));
        assert_eq!(better(&up, Direction::HigherIsBetter), Some(Side::B));
        let down = compare(&high, &low).unwrap();
        assert_eq!(better(&down, Direction::LowerIsBetter), Some(Side::B));
        assert_eq!(better(&down, Direction::HigherIsBetter), Some(Side::A));
    }

    #[test]
    fn nothing_is_better_within_the_noise_or_without_a_direction() {
        let a = [1.0, 2.0, 3.0];
        let overlapping = compare(&a, &[2.5, 3.5, 4.5]).unwrap();
        assert_eq!(better(&overlapping, Direction::LowerIsBetter), None);
        let apart = compare(&a, &[10.0, 11.0, 12.0]).unwrap();
        assert_eq!(better(&apart, Direction::NoPreference), None);
    }

    #[test]
    fn groups_with_different_units_or_directions_are_not_compared() {
        let ms = numbers("ms", Direction::LowerIsBetter, &[1.0]);
        let s = numbers("s", Direction::LowerIsBetter, &[1.0]);
        let ms_up = numbers("ms", Direction::HigherIsBetter, &[1.0]);
        assert!(matches!(
            compare_numbers("t", &ms, &s),
            Err(SummaryError::MixedUnits { ref observation, ref detail })
                if observation == "t" && detail.contains("ms") && detail.contains('s')
        ));
        assert!(matches!(
            compare_numbers("t", &ms, &ms_up),
            Err(SummaryError::MixedUnits { ref observation, ref detail })
                if observation == "t" && detail.contains("lower") && detail.contains("higher")
        ));
        assert!(compare_numbers("t", &ms, &ms).is_ok());
    }

    #[test]
    fn the_error_is_in_percent_of_the_predicted_number_and_the_signed_error_keeps_its_sign() {
        assert_eq!(prediction_errors("m", 100.0, 105.0), Ok((5.0, 5.0)));
        assert_eq!(prediction_errors("m", 100.0, 95.0), Ok((5.0, -5.0)));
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
    fn separated_errors_name_the_group_with_the_lower_error_and_the_signed_difference() {
        let a = predicted_group(&[
            predicted_run(1, "old", 100.0, 80.0, "GB"),
            predicted_run(2, "old", 100.0, 82.0, "GB"),
        ]);
        let b = predicted_group(&[
            predicted_run(3, "new", 100.0, 101.0, "GB"),
            predicted_run(4, "new", 100.0, 102.0, "GB"),
        ]);
        let compared = by_spread(compare_groups("memory", &a, &b).unwrap());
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
        let compared = by_spread(compare_groups("memory", &a, &b).unwrap());
        assert!(compared.comparison.within_spread);
        assert_eq!(compared.better, None);
    }

    #[test]
    fn groups_of_predictions_with_different_units_are_not_compared() {
        let a = predicted_group(&[predicted_run(1, "a", 100.0, 101.0, "GB")]);
        let b = predicted_group(&[predicted_run(2, "b", 100.0, 101.0, "MB")]);
        assert!(matches!(
            compare_groups("memory", &a, &b),
            Err(SummaryError::MixedUnits { ref observation, ref detail })
                if observation == "memory" && detail.contains("GB") && detail.contains("MB")
        ));
    }

    #[test]
    fn a_group_of_predictions_is_not_compared_with_numbers() {
        let a = predicted_group(&[predicted_run(1, "a", 100.0, 101.0, "GB")]);
        let numbers = summarise(&[timed(2, "b", 1.0)], "prompt_ms", Runs::Completed)
            .unwrap()
            .remove(0);
        assert!(matches!(
            compare_groups("memory", &a, &numbers),
            Err(SummaryError::MixedKinds { ref observation, .. }) if observation == "memory"
        ));
    }

    #[test]
    fn a_group_with_no_figures_is_refused_as_no_figures_not_as_a_mix() {
        let numbers = summarise(&[timed(1, "a", 1.0)], "prompt_ms", Runs::All)
            .unwrap()
            .remove(0);
        let empty = GroupSummary {
            key: "b".into(),
            runs: 1,
            not_completed: 1,
            number: None,
            flags: None,
            texts: None,
            predicted: None,
        };
        assert_eq!(
            compare_groups("prompt_ms", &numbers, &empty),
            Err(SummaryError::NoFigures("prompt_ms".into()))
        );
        assert_eq!(
            compare_groups("prompt_ms", &empty, &numbers),
            Err(SummaryError::NoFigures("prompt_ms".into()))
        );
    }

    #[test]
    fn a_group_of_flags_is_not_comparable_with_numbers() {
        let numbers = summarise(&[timed(1, "a", 1.0)], "prompt_ms", Runs::All)
            .unwrap()
            .remove(0);
        let flags = summarise(&[flag(2, "b", true)], "ok", Runs::All)
            .unwrap()
            .remove(0);
        assert!(matches!(
            compare_groups("prompt_ms", &numbers, &flags),
            Err(SummaryError::MixedKinds { ref observation, .. }) if observation == "prompt_ms"
        ));
        assert!(matches!(
            compare_groups("prompt_ms", &flags, &numbers),
            Err(SummaryError::MixedKinds { ref observation, .. }) if observation == "prompt_ms"
        ));
    }

    #[test]
    fn the_exact_test_gives_the_tea_tasting_p_value() {
        let p = fisher_exact(3, 4, 1, 4);
        assert!((p - 34.0 / 70.0).abs() < 1e-12, "{p}");
    }

    #[test]
    fn the_exact_test_gives_the_p_value_of_56_of_60_against_60_of_60() {
        let p = fisher_exact(56, 60, 60, 60);
        assert!((p - 0.1188).abs() < 0.0005, "{p}");
        assert_eq!(format!("{p:.3}"), "0.119");
    }

    #[test]
    fn the_exact_test_is_symmetric_one_for_equal_counts_and_between_zero_and_one() {
        for (ta, na, tb, nb) in [
            (0, 1, 0, 1),
            (1, 1, 0, 1),
            (3, 4, 1, 4),
            (0, 30, 30, 30),
            (7, 20, 13, 25),
            (500, 1000, 520, 1000),
            (0, 0, 2, 5),
        ] {
            let p = fisher_exact(ta, na, tb, nb);
            assert!((0.0..=1.0).contains(&p), "{ta}/{na} {tb}/{nb}: {p}");
            let swapped = fisher_exact(tb, nb, ta, na);
            assert!((p - swapped).abs() < 1e-12, "{p} against {swapped}");
            let flipped = fisher_exact(na - ta, na, nb - tb, nb);
            assert!((p - flipped).abs() < 1e-12, "{p} against {flipped}");
        }
        for (t, n) in [(0, 3), (2, 3), (3, 3), (14, 15), (56, 60)] {
            let p = fisher_exact(t, n, t, n);
            assert!((p - 1.0).abs() < 1e-9, "{t}/{n}: {p}");
        }
        assert!(fisher_exact(0, 500, 500, 500) < 1e-100);
    }

    #[test]
    fn two_groups_of_flags_are_compared_by_their_counts() {
        let compared =
            by_flags(compare_groups("ok", &flags_of("a", 60, 60), &flags_of("b", 56, 60)).unwrap());
        assert_eq!((compared.a.completed, compared.a.total), (60, 60));
        assert_eq!((compared.b.completed, compared.b.total), (56, 60));
        assert_eq!(compared.rate_a, 100.0);
        assert!((compared.rate_b - 56.0 / 60.0 * 100.0).abs() < 1e-9);
        assert!((compared.difference - -(4.0 / 60.0 * 100.0)).abs() < 1e-9);
        assert_eq!(format!("{:.3}", compared.p_value), "0.119");
        assert_eq!(compared.larger, None, "within the noise");
    }

    #[test]
    fn a_clear_difference_of_flags_names_the_group_with_the_larger_share() {
        let compared =
            by_flags(compare_groups("ok", &flags_of("a", 30, 30), &flags_of("b", 15, 30)).unwrap());
        assert!(compared.p_value <= SIGNIFICANCE, "{}", compared.p_value);
        assert_eq!(compared.larger, Some(Side::A));
        let compared =
            by_flags(compare_groups("ok", &flags_of("a", 15, 30), &flags_of("b", 30, 30)).unwrap());
        assert_eq!(compared.larger, Some(Side::B));
    }

    #[test]
    fn three_runs_against_three_never_reach_the_line() {
        let compared =
            by_flags(compare_groups("ok", &flags_of("a", 3, 3), &flags_of("b", 0, 3)).unwrap());
        assert!(
            (compared.p_value - 0.1).abs() < 1e-12,
            "{}",
            compared.p_value
        );
        assert_eq!(compared.larger, None);
    }

    #[test]
    fn numbers_compare_as_before_and_have_no_signed_difference() {
        let a = summarise(
            &[timed(1, "a", 1.0), timed(2, "a", 2.0)],
            "prompt_ms",
            Runs::Completed,
        )
        .unwrap()
        .remove(0);
        let b = summarise(
            &[timed(3, "b", 10.0), timed(4, "b", 11.0)],
            "prompt_ms",
            Runs::Completed,
        )
        .unwrap()
        .remove(0);
        let compared = by_spread(compare_groups("prompt_ms", &a, &b).unwrap());
        assert_eq!(compared.better, Some(Side::A));
        assert_eq!(compared.signed_difference, None);
    }

    #[test]
    fn compare_flags_guards_zero_total_without_nan() {
        let empty = FlagSummary {
            completed: 0,
            total: 0,
        };
        let non_empty = FlagSummary {
            completed: 3,
            total: 4,
        };
        for (a, b) in [(&empty, &empty), (&empty, &non_empty), (&non_empty, &empty)] {
            let cmp = compare_flags(a, b);
            assert!(cmp.rate_a.is_finite() && cmp.rate_b.is_finite() && cmp.difference.is_finite());
            assert_eq!(cmp.p_value, 1.0);
            assert_eq!(cmp.larger, None);
        }
    }

    #[test]
    fn fisher_exact_recurrence_matches_reference_log_factorial() {
        fn reference_fisher(true_a: usize, runs_a: usize, true_b: usize, runs_b: usize) -> f64 {
            let total = runs_a + runs_b;
            let trues = true_a + true_b;
            let mut ln_fact = Vec::with_capacity(total + 1);
            ln_fact.push(0.0_f64);
            for k in 1..=total {
                ln_fact.push(ln_fact[k - 1] + (k as f64).ln());
            }
            let ln_c = |n: usize, k: usize| ln_fact[n] - ln_fact[k] - ln_fact[n - k];
            let ln_p = |x: usize| ln_c(runs_a, x) + ln_c(runs_b, trues - x) - ln_c(total, trues);
            let obs = ln_p(true_a);
            let limit = obs + 1e-7_f64.ln_1p();
            let low = trues.saturating_sub(runs_b);
            let high = trues.min(runs_a);
            (low..=high)
                .map(ln_p)
                .filter(|p| *p <= limit)
                .map(f64::exp)
                .sum::<f64>()
                .clamp(0.0, 1.0)
        }

        for (ta, na, tb, nb) in [
            (0, 0, 0, 0),
            (0, 0, 5, 10),
            (0, 1, 0, 1),
            (1, 1, 0, 1),
            (3, 4, 1, 4),
            (0, 10, 10, 10),
            (5, 10, 5, 10),
            (2, 15, 9, 20),
            (56, 60, 60, 60),
            (120, 200, 155, 220),
            (480, 1000, 520, 1000),
            (1, 500, 0, 500),
        ] {
            let got = fisher_exact(ta, na, tb, nb);
            let want = reference_fisher(ta, na, tb, nb);
            assert!(
                (got - want).abs() < 1e-9,
                "({ta}/{na} vs {tb}/{nb}): got={got} want={want}"
            );
        }
    }

    #[test]
    fn optimized_rank_test_matches_reference_dp_with_and_without_ties() {
        fn reference_rank_exact(a: &[f64], b: &[f64]) -> f64 {
            let n = a.len() + b.len();
            let mut all: Vec<(f64, bool)> = a
                .iter()
                .map(|v| (*v, true))
                .chain(b.iter().map(|v| (*v, false)))
                .collect();
            all.sort_by(|x, y| x.0.total_cmp(&y.0));
            let mut doubled = vec![0usize; n];
            let mut start = 0;
            while start < n {
                let mut end = start;
                while end + 1 < n && all[end + 1].0 == all[start].0 {
                    end += 1;
                }
                for slot in &mut doubled[start..=end] {
                    *slot = start + end + 2;
                }
                start = end + 1;
            }
            let (small_is_a, m) = if a.len() <= b.len() {
                (true, a.len())
            } else {
                (false, b.len())
            };
            let observed: usize = all
                .iter()
                .zip(&doubled)
                .filter(|((_, in_a), _)| *in_a == small_is_a)
                .map(|(_, d)| *d)
                .sum();
            let mean = m * (n + 1);
            let sums = n * (n + 1);
            let mut ways = vec![vec![0.0_f64; sums + 1]; m + 1];
            ways[0][0] = 1.0;
            for (seen, rank) in doubled.iter().enumerate() {
                for j in (1..=m.min(seen + 1)).rev() {
                    for s in (*rank..=sums).rev() {
                        let before = ways[j - 1][s - rank];
                        ways[j][s] += before;
                    }
                }
            }
            let total: f64 = ways[m].iter().sum();
            let far = observed.abs_diff(mean);
            let extreme: f64 = ways[m]
                .iter()
                .enumerate()
                .filter(|(s, _)| s.abs_diff(mean) >= far)
                .map(|(_, w)| *w)
                .sum();
            (extreme / total).clamp(0.0, 1.0)
        }

        let cases: Vec<(Vec<f64>, Vec<f64>)> = vec![
            (vec![1.0, 2.0, 3.0], vec![1.0, 2.0, 3.0]),
            (vec![1.0, 1.0], vec![1.0, 2.0, 3.0, 3.0]),
            (vec![5.0], vec![1.0, 1.0, 5.0, 9.0]),
            (sequence(10, 12), sequence(11, 18)),
            (
                sequence(20, 15)
                    .into_iter()
                    .map(|v| (v * 2.0).round())
                    .collect(),
                sequence(21, 15)
                    .into_iter()
                    .map(|v| (v * 2.0).round())
                    .collect(),
            ),
            (
                sequence(30, 20),
                sequence(31, 25).into_iter().map(|v| v + 4.0).collect(),
            ),
        ];
        for (a, b) in cases {
            let got = rank_test_within(&a, &b, usize::MAX);
            let want = reference_rank_exact(&a, &b);
            assert!((got - want).abs() < 1e-12, "got={got} want={want}");
        }
    }
}
