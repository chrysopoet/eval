//! Two-group comparisons and direction/significance verdicts for numbers, predictions, and flags.

use crate::domain::Direction;
use crate::error::SummaryError;

use super::super::{FlagSummary, GroupSummary, NumberSummary, PredictedSummary};
use super::{fisher_exact, rank_test, spread, SIGNIFICANCE};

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
