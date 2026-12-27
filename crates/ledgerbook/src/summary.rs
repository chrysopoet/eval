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

/// The better side of a comparison: only when the difference is not within the noise and the
/// observation has a direction. Otherwise the difference may be noise, or "better" has no meaning.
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
    let comparison = compare(&a.values, &b.values).expect("a summary holds a number");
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
    /// Those errors themselves, for the rank test of [`compare_predicted`].
    pub errors: Vec<f64>,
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
/// whether it is within the noise ([`compare`]), and the difference of the medians of the signed errors. The units
/// must be the same.
pub fn compare_predicted(
    observation: &str,
    a: &PredictedSummary,
    b: &PredictedSummary,
) -> Result<(Comparison, f64), SummaryError> {
    if a.unit != b.unit {
        return Err(SummaryError::MixedUnits(observation.to_string()));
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
    /// better side, when the difference is not within the noise and the observation has a direction; for flags
    /// the side with the larger share of true, when the difference is not within the noise. One
    /// rule for every caller, so a command that exits on it and a program that reads it agree.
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
    // ln(k!) for k from 0 to the total.
    let mut ln_factorial = Vec::with_capacity(total + 1);
    ln_factorial.push(0.0_f64);
    for k in 1..=total {
        ln_factorial.push(ln_factorial[k - 1] + (k as f64).ln());
    }
    let ln_choose = |n: usize, k: usize| ln_factorial[n] - ln_factorial[k] - ln_factorial[n - k];
    // The probability that `a` holds `x` of the true ones, with every margin fixed.
    let ln_probability =
        |x: usize| ln_choose(runs_a, x) + ln_choose(runs_b, trues - x) - ln_choose(total, trues);
    let observed = ln_probability(true_a);
    // A relative margin, so a table as likely as the observed one is not lost to rounding.
    let limit = observed + 1e-7_f64.ln_1p();
    let low = trues.saturating_sub(runs_b);
    let high = trues.min(runs_a);
    let p: f64 = (low..=high)
        .map(ln_probability)
        .filter(|ln_p| *ln_p <= limit)
        .map(f64::exp)
        .sum();
    p.clamp(0.0, 1.0)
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
    let sums = n * (n + 1);
    if m.saturating_mul(n).saturating_mul(sums) <= exact_work {
        // ways[j][s]: the ways to choose j of the ranks so far with a doubled sum of s.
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
    let rate = |flags: &FlagSummary| flags.completed as f64 / flags.total as f64 * 100.0;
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

/// Compares two groups of one observation: numbers with numbers, predictions with predictions, and
/// flags with flags (ADR dz8c). A group with no figures is refused as `NoFigures`, and two groups
/// of different kinds as `MixedKinds`.
pub fn compare_groups(
    observation: &str,
    a: &GroupSummary,
    b: &GroupSummary,
) -> Result<GroupComparison, SummaryError> {
    if !has_figures(a) || !has_figures(b) {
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
            let comparison = compare_numbers(observation, number_a, number_b)?;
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
                compare_predicted(observation, predicted_a, predicted_b)?;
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
        _ => Err(SummaryError::MixedKinds(observation.to_string())),
    }
}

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
        return Err(SummaryError::NotNumeric(observation.to_string()));
    }
    Ok(())
}

/// Whether a group has any figures of the observation: numbers, a prediction, flags or texts.
fn has_figures(group: &GroupSummary) -> bool {
    group.number.is_some()
        || group.predicted.is_some()
        || group.flags.is_some()
        || group.texts.is_some()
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
    /// The numbers themselves, for the rank test of [`compare_numbers`].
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

/// Whether a run failed: it has the observation `completed`, and it is false.
fn failed(run: &Run) -> bool {
    run.data
        .observations
        .iter()
        .any(|o| o.name == COMPLETED && o.value == Value::Flag(false))
}

/// The observation that says whether a run completed.
const COMPLETED: &str = "completed";

/// How many of `runs` completed and how many did not, by the rule `summary` leaves runs out by: a
/// run did not complete when its observation `completed` is false.
pub fn count_completed(runs: &[Run]) -> (usize, usize) {
    let not_completed = runs.iter().filter(|run| failed(run)).count();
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
        let key = run
            .data
            .group
            .clone()
            .unwrap_or_else(|| format!("run {}", run.id.0));
        let group = self.groups.entry(key).or_default();
        group.runs += 1;
        let skip = self.which == Runs::Completed && self.observation != COMPLETED && failed(run);
        if skip {
            group.not_completed += 1;
        }
        for o in &run.data.observations {
            if o.name == self.observation {
                group.present = true;
                if !skip && group.error.is_none() {
                    group.error = group.record(self.observation, &o.value).err();
                }
            }
        }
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
            return Err(SummaryError::MixedKinds(self.observation.to_owned()));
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
    fn record(&mut self, name: &str, value: &Value) -> Result<(), SummaryError> {
        match value {
            Value::Number {
                value,
                unit,
                better,
            } => {
                match &self.number {
                    None => self.number = Some((unit.clone(), *better)),
                    Some((u, b)) if u == unit && b == better => {}
                    Some(_) => return Err(SummaryError::MixedUnits(name.to_string())),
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
                    Some(_) => return Err(SummaryError::MixedUnits(name.to_string())),
                }
                let (error, signed) = prediction_errors(name, *predicted, *measured)?;
                self.errors.push(error);
                self.signed_errors.push(signed);
            }
            Value::Text(text) => *self.texts.entry(text.clone()).or_default() += 1,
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
            return Err(SummaryError::MixedKinds(name.to_string()));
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
    let mut names: Vec<&str> = Vec::new();
    for observation in runs.iter().flat_map(|run| run.data.observations.iter()) {
        if !names.contains(&observation.name.as_str()) {
            names.push(&observation.name);
        }
    }
    names
        .into_iter()
        .map(|name| Ok((name.to_string(), summarise(runs, name, which)?)))
        .collect()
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

/// Checks that every run read completed. A run with no `completed` observation has no notion of failing
/// and counts as passed, as for [`Runs::Completed`]. No run read does not hold it, so a filter that
/// matches nothing never passes a check.
pub fn check_completed(runs: &[Run]) -> CompletedCheck {
    let failed = runs.iter().filter(|run| failed(run)).count();
    CompletedCheck {
        runs: runs.len(),
        failed,
        met: !runs.is_empty() && failed == 0,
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
/// [`summarise`].
pub fn check_one_value(runs: &[Run], observation: &str, which: Runs) -> OneValueCheck {
    let mut distinct: Vec<&Value> = Vec::new();
    let mut carried = 0;
    let read = runs
        .iter()
        .filter(|run| which == Runs::All || observation == COMPLETED || !failed(run));
    for value in read.flat_map(|run| {
        run.data
            .observations
            .iter()
            .filter(|o| o.name == observation)
            .map(|o| &o.value)
    }) {
        carried += 1;
        if !distinct.contains(&value) {
            distinct.push(value);
        }
    }
    OneValueCheck {
        observation: observation.to_string(),
        runs: carried,
        values: distinct.len(),
        met: distinct.len() == 1,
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
/// figures of it. The groups are those [`summarise`] gives for the observation. An observation of
/// flags, text or predictions is refused as [`SummaryError::NotNumeric`]: only numbers have a
/// median in their unit.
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
    let mut counted = 0;
    let mut over = Vec::new();
    let mut in_unit = bound.value;
    for group in groups {
        if group.flags.is_some() || group.texts.is_some() || group.predicted.is_some() {
            return Err(SummaryError::NotNumeric(observation.to_string()));
        }
        if let Some(numbers) = &group.number {
            in_unit = match &bound.unit {
                Some(unit) => crate::unit::convert(bound.value, unit, &numbers.unit)
                    .ok_or_else(|| SummaryError::UnitMismatch(observation.to_string()))?,
                None if crate::unit::is_memory(&numbers.unit) => {
                    return Err(SummaryError::UnitRequired(observation.to_string()));
                }
                None => bound.value,
            };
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
        // Not worse: the side itself is better, or nothing is named; only the other side better fails.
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
            values: vec![value],
        };
        let error = compare_numbers("t", &group(-f64::MAX), &group(f64::MAX)).unwrap_err();
        assert_eq!(error, SummaryError::OutOfRange("t".into()));
        assert!(compare_numbers("t", &group(-1.0), &group(1.0)).is_ok());
    }

    #[test]
    fn the_rank_test_matches_counts_worked_out_by_hand() {
        // Every way to pick 3 of the ranks 1 to 6 has a sum 6 to 15; 14 of the 20 are as far from
        // 10.5 as 9 is, or farther.
        assert!((rank_test(&[1.0, 3.0, 5.0], &[2.0, 4.0, 6.0]) - 0.7).abs() < 1e-12);
        // Fully apart, three against three: 2 of 20 at the two ends.
        assert!((rank_test(&[1.0, 2.0, 3.0], &[4.0, 5.0, 6.0]) - 0.1).abs() < 1e-12);
        // Four against four: 2 of 70.
        let p = rank_test(&[1.0, 2.0, 3.0, 4.0], &[5.0, 6.0, 7.0, 8.0]);
        assert!((p - 2.0 / 70.0).abs() < 1e-12, "{p}");
        // A tie shares its rank: ranks 1, 2.5, 2.5, 4, and 4 of the 6 pairs are as far from 5.
        assert!((rank_test(&[1.0, 2.0], &[2.0, 3.0]) - 4.0 / 6.0).abs() < 1e-12);
        // Nothing separates numbers that are all the same.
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
        // Two groups of 50 whose ranges overlap, the second 6% lower.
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
            let s = sequence(seed, 5);
            let c = compare(&s, &s).unwrap();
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
        assert_eq!(
            summarise_all(&runs, Runs::All),
            Err(SummaryError::MixedUnits("prompt_ms".into()))
        );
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
        assert_eq!(
            summarise(&runs, "prompt_ms", Runs::Completed),
            Err(SummaryError::MixedUnits("prompt_ms".into()))
        );
    }

    fn spread_of(values: &[f64]) -> Spread {
        spread(values).unwrap()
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

    fn numbers(unit: &str, better: Direction, values: &[f64]) -> NumberSummary {
        NumberSummary {
            unit: unit.into(),
            better,
            spread: spread_of(values),
            values: values.to_vec(),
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
            summarise(&runs, "prompt_ms", Runs::Completed),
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
        assert_eq!(
            summarise(&runs, "memory", Runs::Completed),
            Err(SummaryError::MixedUnits("memory".into()))
        );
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
        assert_eq!(
            summarise(&[with_number], "memory", Runs::Completed),
            Err(SummaryError::MixedKinds("memory".into()))
        );
        let mut with_flag = predicted_run(1, "g", 100.0, 101.0, "GB");
        with_flag.data.observations.push(Observation {
            name: "memory".into(),
            value: Value::Flag(true),
        });
        assert_eq!(
            summarise(&[with_flag], "memory", Runs::Completed),
            Err(SummaryError::MixedKinds("memory".into()))
        );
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
        assert_eq!(
            summarise(&[timed(1, "g", 1.0), texted], "prompt_ms", Runs::All),
            Err(SummaryError::MixedKinds("prompt_ms".into()))
        );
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
        assert_eq!(
            compare_groups("memory", &a, &b),
            Err(SummaryError::MixedUnits("memory".into()))
        );
    }

    #[test]
    fn a_group_of_predictions_is_not_compared_with_numbers() {
        let a = predicted_group(&[predicted_run(1, "a", 100.0, 101.0, "GB")]);
        let numbers = summarise(&[timed(2, "b", 1.0)], "prompt_ms", Runs::Completed)
            .unwrap()
            .remove(0);
        assert_eq!(
            compare_groups("memory", &a, &numbers),
            Err(SummaryError::MixedKinds("memory".into()))
        );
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
        assert_eq!(
            compare_groups("prompt_ms", &numbers, &flags),
            Err(SummaryError::MixedKinds("prompt_ms".into()))
        );
        assert_eq!(
            compare_groups("prompt_ms", &flags, &numbers),
            Err(SummaryError::MixedKinds("prompt_ms".into()))
        );
    }

    fn flags_of(group: &str, trues: usize, total: usize) -> GroupSummary {
        let runs: Vec<Run> = (0..total)
            .map(|i| flag(i as i64, group, i < trues))
            .collect();
        summarise(&runs, "ok", Runs::All).unwrap().remove(0)
    }

    fn by_flags(compared: GroupComparison) -> FlagComparison {
        match compared {
            GroupComparison::Flags(flags) => flags,
            other => panic!("not compared by flags: {other:?}"),
        }
    }

    /// Fisher's tea-tasting table: 3 of 4 against 1 of 4. The tables with these margins have the
    /// chances 1, 16, 36, 16 and 1 in 70; those no more likely than 16 sum to 34.
    #[test]
    fn the_exact_test_gives_the_tea_tasting_p_value() {
        let p = fisher_exact(3, 4, 1, 4);
        assert!((p - 34.0 / 70.0).abs() < 1e-12, "{p}");
    }

    /// 56 of 60 against 60 of 60. The tables with 116 true have `a` holding 56 to 60 of them; from
    /// the definition, C(60,x)·C(60,116−x)/C(120,116) is 0.0594 for 56 and for 60 (by symmetry), and
    /// the tables no more likely than those are the ones at either end: p = 0.1188.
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
    fn an_observation_carried_only_as_text_cannot_be_compared() {
        let mut texted = flag(1, "a", true);
        texted.data.observations = vec![Observation {
            name: "note".into(),
            value: Value::Text("hi".into()),
        }];
        assert_eq!(
            check_comparable(std::slice::from_ref(&texted), "note"),
            Err(SummaryError::NotNumeric("note".into()))
        );
        assert_eq!(check_comparable(&[flag(2, "a", true)], "ok"), Ok(()));
        assert_eq!(check_comparable(&[texted], "missing"), Ok(()));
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
            Err(SummaryError::NotNumeric(COMPLETED.into()))
        );
        let predicted = [run_with(8, "p", None, vec![memory(10.0, 11.0)])];
        let predicted = summarise(&predicted, "memory", Runs::Completed).unwrap();
        assert_eq!(
            check_median_at_most(&predicted, "memory", &Bound::number(1.0)),
            Err(SummaryError::NotNumeric("memory".into()))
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

        // The bug: 19069665280 as a bare number was always met against figures in MiB.
        assert_eq!(
            bound(Bound::number(19_069_665_280.0)),
            Err(SummaryError::UnitRequired("peak".into()))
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
            Err(SummaryError::UnitMismatch("peak".into()))
        );

        // A unit that is not a memory unit keeps its bare bound.
        let times = [run_with(2, "t", Some(true), vec![ms(5.0)])];
        let times = summarise(&times, "prompt_ms", Runs::Completed).unwrap();
        assert!(
            check_median_at_most(&times, "prompt_ms", &Bound::number(5.0))
                .unwrap()
                .met
        );
        assert_eq!(
            check_median_at_most(&times, "prompt_ms", &Bound::in_unit(5.0, "MiB")),
            Err(SummaryError::UnitMismatch("prompt_ms".into()))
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
        // Lower is better: image is worse than host by 20 of host's 101, about 19.8 %.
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

        // Higher is better: slow is worse than quick by 25 of quick's 100, 25 %.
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

        // Flags have no median.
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

    /// A run of group `group` with the given observations, and, when `passed` is set, a `completed` flag.
    fn run_with(
        id: i64,
        group: &str,
        passed: Option<bool>,
        mut observations: Vec<Observation>,
    ) -> Run {
        if let Some(flag) = passed {
            observations.push(Observation {
                name: "completed".into(),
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
            let group = summarise(&runs, "completed", which).unwrap().remove(0);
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
        // Comparing it is refused as a group with no figures, not as a mix, and not a panic.
        assert_eq!(
            compare_groups("prompt_ms", bad, &groups[1]),
            Err(SummaryError::NoFigures("prompt_ms".into()))
        );
        // A group that carried no such observation at all stays unlisted.
        assert!(summarise(&runs, "missing", Runs::Completed)
            .unwrap()
            .is_empty());
    }
}
