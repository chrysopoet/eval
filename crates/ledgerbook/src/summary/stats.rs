//! Spreads, rank and exact tests, intervals, and group comparisons.

use crate::domain::Direction;
use crate::error::SummaryError;

use super::{FlagSummary, GroupSummary, NumberSummary, PredictedSummary};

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

/// `b` against `a` (ADR j3at): the difference of medians, and whether it may be noise. It is not
/// noise when the rank test ([`rank_test`]) says so at [`SIGNIFICANCE`], or when the ranges of the
/// two groups do not overlap. The second rule is for groups too small for the first: three runs
/// each can never reach 0.05 (the least p is 0.1), and the ranges are all there is to go on.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    /// The median of `b` minus the median of `a`.
    pub difference: f64,
    /// The p-value of the rank test of the two groups' numbers ([`rank_test`]).
    pub p_value: f64,
    /// Whether the difference may be noise: `p_value` is above [`SIGNIFICANCE`] and the ranges of
    /// the two groups overlap.
    pub within_spread: bool,
}

/// Compares the numbers of `b` against those of `a`, the baseline; `None` when either has none.
///
/// # Panics
///
/// When a number is not finite.
pub fn compare(a: &[f64], b: &[f64]) -> Option<Comparison> {
    let (spread_a, spread_b) = (spread(a)?, spread(b)?);
    let p_value = rank_test(a, b);
    let overlap = spread_a.min <= spread_b.max && spread_b.min <= spread_a.max;
    Some(Comparison {
        difference: spread_b.median - spread_a.median,
        p_value,
        within_spread: p_value > SIGNIFICANCE && overlap,
    })
}

/// A side of a comparison: `A` is the baseline, `B` the group compared with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The first group, the baseline.
    A,
    /// The second group.
    B,
}

/// Maps a non-zero signed difference (`b - a`) to the better side under `direction`.
pub(crate) fn better_for_delta(delta: f64, direction: Direction) -> Option<Side> {
    if delta == 0.0 || !delta.is_finite() {
        return None;
    }
    let b_is_higher = delta > 0.0;
    match direction {
        Direction::NoPreference => None,
        Direction::HigherIsBetter => Some(if b_is_higher { Side::B } else { Side::A }),
        Direction::LowerIsBetter => Some(if b_is_higher { Side::A } else { Side::B }),
    }
}

/// The better side of a comparison: only when the difference is not within the noise and the
/// observation has a direction. Otherwise the difference may be noise, or "better" has no meaning.
pub fn better(comparison: &Comparison, direction: Direction) -> Option<Side> {
    if comparison.within_spread {
        return None;
    }
    better_for_delta(comparison.difference, direction)
}

/// Compares two groups' numbers. They must have the same unit and direction: comparing milliseconds
/// with seconds would give a wrong answer, not a failure.
pub fn compare_numbers(
    observation: &str,
    a: &NumberSummary,
    b: &NumberSummary,
) -> Result<Comparison, SummaryError> {
    if a.unit != b.unit || a.better != b.better {
        return Err(SummaryError::MixedUnits {
            observation: observation.to_string(),
            detail: format!(
                "'{}' ({}) vs '{}' ({})",
                a.unit,
                a.better.name(),
                b.unit,
                b.better.name()
            ),
        });
    }
    let comparison = compare(&a.values, &b.values).expect("a summary holds a number");
    // Two groups so far apart that the difference is not a number: refused, not printed as null.
    if !comparison.difference.is_finite() {
        return Err(SummaryError::OutOfRange(observation.to_string()));
    }
    Ok(comparison)
}

/// The error and the signed error of one prediction, in percent of the predicted number. A
/// prediction of 0 has no relative error, and an error too large to be a number is out of range.
pub(crate) fn prediction_errors(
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
/// whether it is within the noise ([`compare`]), and the difference of the medians of the signed
/// errors. The units must be the same.
pub fn compare_predicted(
    observation: &str,
    a: &PredictedSummary,
    b: &PredictedSummary,
) -> Result<(Comparison, f64), SummaryError> {
    if a.unit != b.unit {
        return Err(SummaryError::MixedUnits {
            observation: observation.to_string(),
            detail: format!("'{}' vs '{}'", a.unit, b.unit),
        });
    }
    let comparison = compare(&a.errors, &b.errors).expect("a summary holds an error");
    let signed_difference = b.signed_error.median - a.signed_error.median;
    if !comparison.difference.is_finite() || !signed_difference.is_finite() {
        return Err(SummaryError::OutOfRange(observation.to_string()));
    }
    Ok((comparison, signed_difference))
}

/// How two groups of numbers, or of predictions, compare.
#[derive(Debug, Clone, PartialEq)]
pub struct SpreadComparison {
    /// The difference of the medians (of the errors, for predictions) and whether it is noise.
    pub comparison: Comparison,
    /// The better group, when the difference is not within the noise and the observation has a
    /// direction.
    pub better: Option<Side>,
    /// For predictions only: the difference of the medians of the signed errors.
    pub signed_difference: Option<f64>,
}

/// The p-value at or below which two shares of true are said to differ (ADR dz8c). It is
/// benchstat's default, and has no setting.
pub const SIGNIFICANCE: f64 = 0.05;

/// How two groups of flags compare (ADR dz8c): their counts, their shares of true, and the chance
/// of a split as uneven as theirs if they shared one rate.
#[derive(Debug, Clone, PartialEq)]
pub struct FlagComparison {
    /// The flags of `a`, the baseline: how many are true, of how many.
    pub a: FlagSummary,
    /// The flags of `b`.
    pub b: FlagSummary,
    /// The share of true in `a`, in percent.
    pub rate_a: f64,
    /// The share of true in `b`, in percent.
    pub rate_b: f64,
    /// `rate_b - rate_a`, in percentage points.
    pub difference: f64,
    /// The p-value of Fisher's exact test, two-sided ([`fisher_exact`]). It treats every run as
    /// independent of the others.
    pub p_value: f64,
    /// The group with the larger share of true, when `p_value` is at most [`SIGNIFICANCE`];
    /// `None` when the difference is within the noise.
    pub larger: Option<Side>,
}

/// How two groups compare, by the kind of their observation.
#[derive(Debug, Clone, PartialEq)]
pub enum GroupComparison {
    /// Two groups of numbers, or two of predictions: by their medians and a rank test.
    Spread(SpreadComparison),
    /// Two groups of flags: by their counts (ADR dz8c).
    Flags(FlagComparison),
}

impl GroupComparison {
    /// The side the verdict names, or `None` when it names none: for numbers and predictions the
    /// better side, when the difference is not within the noise and the observation has a
    /// direction; for flags the side with the larger share of true, when the difference is not
    /// within the noise. One rule for every caller, so a command that exits on it and a program
    /// that reads it agree.
    pub fn favoured(&self) -> Option<Side> {
        match self {
            GroupComparison::Spread(compared) => compared.better,
            GroupComparison::Flags(compared) => compared.larger,
        }
    }

    /// Whether the verdict does not name the other side as better: `side` is the better one, or
    /// the groups are within the noise, or the verdict names none. The one rule for a check that
    /// a change made nothing worse.
    pub fn not_worse(&self, side: Side) -> bool {
        match self.favoured() {
            None => true,
            Some(favoured) => favoured == side,
        }
    }
}

/// The p-value of Fisher's exact test, two-sided, for `true_a` of `runs_a` against `true_b` of
/// `runs_b`: the chance, if both groups share one rate, of a split of the true ones at least as
/// uneven as this one. It is the sum of the probabilities of every table with the same margins
/// that is no more likely than the one observed. It is exact for any count, and lies in 0 to 1.
///
/// # Panics
///
/// When a count of true is larger than its count of runs.
pub fn fisher_exact(true_a: usize, runs_a: usize, true_b: usize, runs_b: usize) -> f64 {
    assert!(
        true_a <= runs_a && true_b <= runs_b,
        "a count of true is larger than its count of runs"
    );
    let total = runs_a + runs_b;
    let trues = true_a + true_b;
    let low = trues.saturating_sub(runs_b);
    let high = trues.min(runs_a);
    if low == high {
        return 1.0;
    }
    // Mode of the hypergeometric distribution: P(mode) is the global maximum, so ratios
    // r(x) = P(x) / P(mode) stay in [0, 1] without overflow or O(N) table allocation.
    let mode = (((runs_a as u128 + 1) * (trues as u128 + 1)) / (total as u128 + 2)) as usize;
    let mode = mode.clamp(low, high);
    if true_a == mode {
        return 1.0;
    }
    let step_right = |x: usize| -> f64 {
        ((runs_a - x) as f64 * (trues - x) as f64)
            / ((x + 1) as f64 * (runs_b + x + 1 - trues) as f64)
    };
    let step_left = |x: usize| -> f64 {
        (x as f64 * (runs_b + x - trues) as f64)
            / ((runs_a - x + 1) as f64 * (trues - x + 1) as f64)
    };
    // Walk from mode to true_a to obtain r(true_a).
    let mut observed = 1.0_f64;
    if true_a > mode {
        for x in mode..true_a {
            observed *= step_right(x);
            if observed == 0.0 {
                break;
            }
        }
    } else {
        for x in ((true_a + 1)..=mode).rev() {
            observed *= step_left(x);
            if observed == 0.0 {
                break;
            }
        }
    }
    // A relative margin, so a table as likely as the observed one is not lost to rounding.
    let limit = observed * (1.0 + 1e-7);
    let mut total_r = 1.0_f64;
    let mut extreme_r = if 1.0 <= limit { 1.0 } else { 0.0 };
    let mut r = 1.0_f64;
    for x in mode..high {
        r *= step_right(x);
        total_r += r;
        if r <= limit {
            extreme_r += r;
        }
        if r == 0.0 {
            break;
        }
    }
    let mut r = 1.0_f64;
    for x in ((low + 1)..=mode).rev() {
        r *= step_left(x);
        total_r += r;
        if r <= limit {
            extreme_r += r;
        }
        if r == 0.0 {
            break;
        }
    }
    (extreme_r / total_r).clamp(0.0, 1.0)
}

/// The p-value of the Mann-Whitney rank test, two-sided (ADR j3at): the chance, if both groups
/// came from one distribution, of a sum of ranks in the smaller group at least as far from its
/// expected sum as the one observed. Ties share the mean of their ranks. It is exact, by counting
/// every way of choosing the smaller group's ranks, while that count stays bounded
/// (`EXACT_WORK`), and a normal approximation with a correction for ties and for continuity
/// beyond it. It lies in 0 to 1. Two groups of three can never reach 0.05 (the least p is 0.1):
/// three runs are too few for it to tell, which is not a fault.
///
/// # Panics
///
/// When a group is empty or holds a number that is not finite.
pub fn rank_test(a: &[f64], b: &[f64]) -> f64 {
    rank_test_within(a, b, EXACT_WORK)
}

/// [`rank_test`] with the work up to which it counts exactly given, so a test can compare the two
/// ways.
fn rank_test_within(a: &[f64], b: &[f64], exact_work: usize) -> f64 {
    assert!(!a.is_empty() && !b.is_empty(), "a group has no numbers");
    assert!(
        a.iter().chain(b).all(|v| v.is_finite()),
        "a number is not finite"
    );
    let n = a.len() + b.len();
    // The groups' numbers in one list, each with its group, and the twice-rank of each: twice, so a
    // rank shared by two ties (a half) stays a whole number.
    let mut all: Vec<(f64, bool)> = a
        .iter()
        .map(|v| (*v, true))
        .chain(b.iter().map(|v| (*v, false)))
        .collect();
    all.sort_by(|x, y| x.0.total_cmp(&y.0));
    let mut doubled = vec![0usize; n];
    // The sizes of the runs of tied numbers, for the variance.
    let mut ties = Vec::new();
    let mut start = 0;
    while start < n {
        let mut end = start;
        while end + 1 < n && all[end + 1].0 == all[start].0 {
            end += 1;
        }
        // The ranks start+1 to end+1 average (start+end+2)/2, twice that is start+end+2.
        for slot in &mut doubled[start..=end] {
            *slot = start + end + 2;
        }
        ties.push(end - start + 1);
        start = end + 1;
    }
    // The smaller group is the one counted; the test is the same from either side.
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
    if observed == mean {
        return 1.0;
    }
    let sums = n * (n + 1);
    if m.saturating_mul(n).saturating_mul(sums) <= exact_work {
        // Prefix sums of sorted `doubled` give tight reachable sum bounds for every (seen, j).
        let mut prefix = Vec::with_capacity(n + 1);
        prefix.push(0usize);
        for &rank in &doubled {
            prefix.push(prefix[prefix.len() - 1] + rank);
        }
        let max_sum = prefix[n] - prefix[n - m];
        let stride = max_sum + 1;
        // Flat 1D table: ways[j * stride + s] counts ways to choose j ranks with doubled sum s.
        let mut ways = vec![0.0_f64; (m + 1) * stride];
        ways[0] = 1.0;
        for (seen, &rank) in doubled.iter().enumerate() {
            let remaining = n - 1 - seen;
            let j_min = m.saturating_sub(remaining).max(1);
            let j_max = m.min(seen + 1);
            for j in (j_min..=j_max).rev() {
                let min_prev = prefix[j - 1];
                let max_prev = prefix[seen] - prefix[seen - (j - 1)];
                let (prev_rows, curr_rows) = ways.split_at_mut(j * stride);
                let src = &prev_rows[(j - 1) * stride + min_prev..=(j - 1) * stride + max_prev];
                let dst = &mut curr_rows[min_prev + rank..=max_prev + rank];
                for (d, &s) in dst.iter_mut().zip(src) {
                    *d += s;
                }
            }
        }
        let final_row = &ways[m * stride..(m + 1) * stride];
        let min_final = prefix[m];
        let far = observed.abs_diff(mean);
        let mut total = 0.0_f64;
        let mut extreme = 0.0_f64;
        for (s, &w) in final_row
            .iter()
            .enumerate()
            .skip(min_final)
            .take(max_sum - min_final + 1)
        {
            total += w;
            if s.abs_diff(mean) >= far {
                extreme += w;
            }
        }
        return (extreme / total).clamp(0.0, 1.0);
    }
    // The normal approximation, on U = the smaller group's sum of ranks less its least possible.
    let (nm, nl) = (m as f64, (n - m) as f64);
    let nf = n as f64;
    let tie_term: f64 = ties
        .iter()
        .map(|t| (*t as f64).powi(3) - *t as f64)
        .sum::<f64>()
        / (nf * (nf - 1.0));
    let variance = nm * nl / 12.0 * (nf + 1.0 - tie_term);
    if variance <= 0.0 {
        // Every number is the same: nothing separates the groups.
        return 1.0;
    }
    let off = (observed as f64 / 2.0 - nm * (nf + 1.0) / 2.0).abs();
    if off <= 0.5 {
        return 1.0;
    }
    let z = (off - 0.5) / variance.sqrt();
    erfc(z / std::f64::consts::SQRT_2).clamp(0.0, 1.0)
}

/// The work, in table cells, up to which `rank_test` counts exactly: 50 runs against 50 fit.
const EXACT_WORK: usize = 100_000_000;

/// The complementary error function, to a relative error under 1.2e-7 (Numerical Recipes, `erfcc`).
fn erfc(x: f64) -> f64 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.5 * z);
    let poly = -z * z - 1.26551223
        + t * (1.00002368
            + t * (0.37409196
                + t * (0.09678418
                    + t * (-0.18628806
                        + t * (0.27886807
                            + t * (-1.13520398
                                + t * (1.48851587 + t * (-0.82215223 + t * 0.17087277))))))));
    let r = t * poly.exp();
    if x >= 0.0 {
        r
    } else {
        2.0 - r
    }
}

/// Newcombe's independent 95% interval for B minus A in percentage points.
/// Returns no bounds for empty groups or impossible success counts.
pub fn difference_interval(a: &FlagSummary, b: &FlagSummary) -> Option<(f64, f64)> {
    let (pa, la, ua) = wilson(a)?;
    let (pb, lb, ub) = wilson(b)?;
    let delta = pb - pa;
    Some((
        100.0 * (delta - (pb - lb).hypot(ua - pa)),
        100.0 * (delta + (ub - pb).hypot(pa - la)),
    ))
}

/// Proportion and Wilson score limits without continuity correction.
fn wilson(group: &FlagSummary) -> Option<(f64, f64, f64)> {
    if group.total == 0 || group.completed > group.total {
        return None;
    }
    const Z: f64 = 1.959_963_984_540_054;
    let n = group.total as f64;
    let p = group.completed as f64 / n;
    let z2 = Z * Z;
    let center = (group.completed as f64 + z2 / 2.0) / (n + z2);
    let radius = Z * (n * p * (1.0 - p) + z2 / 4.0).sqrt() / (n + z2);
    Some((p, (center - radius).max(0.0), (center + radius).min(1.0)))
}

/// Compares two groups' flags (ADR dz8c).
pub fn compare_flags(a: &FlagSummary, b: &FlagSummary) -> FlagComparison {
    let rate = |flags: &FlagSummary| {
        if flags.total == 0 {
            0.0
        } else {
            flags.completed as f64 / flags.total as f64 * 100.0
        }
    };
    let (rate_a, rate_b) = (rate(a), rate(b));
    let p_value = fisher_exact(a.completed, a.total, b.completed, b.total);
    let larger = if p_value > SIGNIFICANCE || rate_a == rate_b {
        None
    } else if rate_b > rate_a {
        Some(Side::B)
    } else {
        Some(Side::A)
    };
    FlagComparison {
        a: a.clone(),
        b: b.clone(),
        rate_a,
        rate_b,
        difference: rate_b - rate_a,
        p_value,
        larger,
    }
}

fn group_kind_name(group: &GroupSummary) -> &'static str {
    if group.number.is_some() {
        "number"
    } else if group.predicted.is_some() {
        "predicted"
    } else if group.flags.is_some() {
        "flag"
    } else if group.texts.is_some() {
        "text"
    } else {
        "empty"
    }
}

/// Compares two groups of one observation: numbers with numbers, predictions with predictions, and
/// flags with flags (ADR dz8c). A group with no figures is refused as `NoFigures`, and two groups
/// of different kinds as `MixedKinds`.
pub fn compare_groups(
    observation: &str,
    a: &GroupSummary,
    b: &GroupSummary,
) -> Result<GroupComparison, SummaryError> {
    if !a.has_figures() || !b.has_figures() {
        return Err(SummaryError::NoFigures(observation.to_string()));
    }
    match (a, b) {
        (
            GroupSummary {
                number: Some(number_a),
                ..
            },
            GroupSummary {
                number: Some(number_b),
                ..
            },
        ) => {
            let comparison =
                compare_numbers(observation, number_a, number_b).map_err(|err| match err {
                    SummaryError::MixedUnits {
                        observation,
                        detail,
                    } => SummaryError::MixedUnits {
                        observation,
                        detail: format!("groups '{}' and '{}': {detail}", a.key, b.key),
                    },
                    other => other,
                })?;
            let better = better(&comparison, number_a.better);
            Ok(GroupComparison::Spread(SpreadComparison {
                comparison,
                better,
                signed_difference: None,
            }))
        }
        (
            GroupSummary {
                predicted: Some(predicted_a),
                ..
            },
            GroupSummary {
                predicted: Some(predicted_b),
                ..
            },
        ) => {
            let (comparison, signed_difference) =
                compare_predicted(observation, predicted_a, predicted_b).map_err(
                    |err| match err {
                        SummaryError::MixedUnits {
                            observation,
                            detail,
                        } => SummaryError::MixedUnits {
                            observation,
                            detail: format!("groups '{}' and '{}': {detail}", a.key, b.key),
                        },
                        other => other,
                    },
                )?;
            let better = better(&comparison, Direction::LowerIsBetter);
            Ok(GroupComparison::Spread(SpreadComparison {
                comparison,
                better,
                signed_difference: Some(signed_difference),
            }))
        }
        (
            GroupSummary {
                flags: Some(flags_a),
                ..
            },
            GroupSummary {
                flags: Some(flags_b),
                ..
            },
        ) => Ok(GroupComparison::Flags(compare_flags(flags_a, flags_b))),
        _ => Err(SummaryError::MixedKinds {
            observation: observation.to_string(),
            detail: format!(
                "group '{}' is {} and group '{}' is {}",
                a.key,
                group_kind_name(a),
                b.key,
                group_kind_name(b)
            ),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Observation, Run, RunData, RunId, Value};
    use crate::summary::{summarise, Runs};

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
