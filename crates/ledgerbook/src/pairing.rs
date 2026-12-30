//! Paired comparison of two groups (ADR 3e7w): the runs of the two groups are paired by the value of
//! one condition, and the differences of the pairs are tested. Pairing removes what the runs share
//! under that condition, such as one session or one case, from the noise of the comparison.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::domain::{Direction, Kind, Run, Value};
use crate::summary::{better_for_delta, spread, Side, SIGNIFICANCE};

/// Why [`signed_rank_p`] could not compute an exact two-sided p-value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignedRankError {
    /// One or more paired differences were NaN or infinite.
    NonFiniteDifference,
    /// More than [`MAX_DIFFERING`] pairs had nonzero differences.
    TooManyDiffering {
        /// Number of nonzero differences observed.
        differing: usize,
        /// Maximum supported by the exact test ([`MAX_DIFFERING`]).
        limit: usize,
    },
    /// Rank sum or distribution size exceeded integer bounds.
    Overflow,
    /// Allocating the exact rank distribution failed.
    AllocationFailed,
}

impl fmt::Display for SignedRankError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonFiniteDifference => {
                write!(f, "the exact signed-rank test requires finite differences")
            }
            Self::TooManyDiffering { differing, limit } => write!(
                f,
                "the exact signed-rank test supports at most {limit} nonzero differences (got {differing})"
            ),
            Self::Overflow => write!(f, "rank distribution size overflow"),
            Self::AllocationFailed => write!(f, "cannot allocate exact rank distribution"),
        }
    }
}

impl std::error::Error for SignedRankError {}

/// Why [`analyse`] refused a paired comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingError {
    /// Both sides named the same group.
    SameGroup(String),
    /// One of the requested groups does not appear in the selection.
    UnknownGroup {
        /// The missing group name.
        group: String,
        /// Groups present in the selection, sorted.
        known: Vec<String>,
    },
    /// The observation is not numeric in one of the compared groups.
    NotNumeric {
        /// The observation name.
        observation: String,
        /// The group where the non-numeric value was found.
        group: String,
        /// The kind found instead of `Kind::Number`.
        found: Kind,
    },
    /// The observation uses different units or directions within or across the two groups.
    InconsistentUnits {
        /// The observation name.
        observation: String,
        /// First group name.
        a: String,
        /// Second group name.
        b: String,
        /// Which units or directions conflicted.
        detail: String,
    },
    /// No value of the pairing condition had usable numeric figures on both sides.
    NoSharedPairs {
        /// The pairing condition key.
        key: String,
        /// The observation name.
        observation: String,
        /// First group name.
        a: String,
        /// Second group name.
        b: String,
    },
    /// Fewer than [`MIN_DIFFERING`] matched pairs had nonzero differences.
    TooFewDiffering {
        /// The observation name.
        observation: String,
        /// First group name.
        a: String,
        /// Second group name.
        b: String,
        /// The pairing condition key.
        key: String,
        /// Number of differing matched pairs observed.
        differing: usize,
        /// Minimum required ([`MIN_DIFFERING`]).
        required: usize,
    },
    /// The exact signed-rank test refused the paired differences.
    SignedRank(SignedRankError),
}

impl fmt::Display for PairingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SameGroup(group) => write!(
                f,
                "choose two different groups instead of '{group}' twice"
            ),
            Self::UnknownGroup { group, known } => {
                if known.is_empty() {
                    write!(f, "unknown group '{group}' in the selection")
                } else {
                    write!(
                        f,
                        "unknown group '{group}' in the selection; available groups: {}",
                        known.join(", ")
                    )
                }
            }
            Self::NotNumeric {
                observation,
                group,
                found,
            } => write!(
                f,
                "'{observation}' must be numeric in group '{group}' (found {})",
                found.name()
            ),
            Self::InconsistentUnits {
                observation,
                a,
                b,
                detail,
            } => write!(
                f,
                "'{observation}' has inconsistent units or directions in '{a}' and '{b}' ({detail})"
            ),
            Self::NoSharedPairs {
                key,
                observation,
                a,
                b,
            } => write!(
                f,
                "no shared usable '{key}' for '{observation}' in '{a}' and '{b}'"
            ),
            Self::TooFewDiffering {
                observation,
                a,
                b,
                key,
                differing,
                required,
            } => write!(
                f,
                "only {differing} pairs of '{a}' and '{b}' by '{key}' differ for '{observation}'; the paired test needs at least {required}"
            ),
            Self::SignedRank(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for PairingError {}

impl From<SignedRankError> for PairingError {
    fn from(error: SignedRankError) -> Self {
        Self::SignedRank(error)
    }
}

/// The result of a paired comparison of one observation (ADR 3e7w).
#[derive(Debug, Clone, PartialEq)]
pub struct Paired {
    /// How many pairs had a number on each side.
    pub pairs: usize,
    /// The median of the differences, `b` minus `a`.
    pub median_difference: f64,
    /// The two-sided p-value of the signed-rank test of the differences.
    pub p_value: f64,
    /// Whether the difference is within the noise: p is above 0.05.
    pub within_noise: bool,
    /// The better side, when the difference is beyond the noise and the observation has a direction.
    pub better: Option<Side>,
}

/// The pairs of one observation: for each value of `key` that both groups have, the median of
/// group `a`'s numbers and of group `b`'s, as `(value, a, b)`, in the order of the values. Failed
/// runs are left out unless `include_failed`; runs without `key` or without the observation are
/// left out too.
pub fn pairs(
    runs: &[Run],
    observation: &str,
    group_a: &str,
    group_b: &str,
    key: &str,
    include_failed: bool,
) -> Vec<(String, f64, f64)> {
    let mut sides: BTreeMap<&str, (Vec<f64>, Vec<f64>)> = BTreeMap::new();
    for run in runs {
        let Some(group) = run.data.group.as_deref() else {
            continue;
        };
        if group != group_a && group != group_b {
            continue;
        }
        if !include_failed && run.is_failed() {
            continue;
        }
        let (Some(value), Some(number)) = (
            run.data.conditions.get(key),
            run.data
                .observations
                .iter()
                .find_map(|o| match (&o.name, &o.value) {
                    (name, Value::Number { value, .. }) if name == observation => Some(*value),
                    _ => None,
                }),
        ) else {
            continue;
        };
        let entry = sides.entry(value.as_str()).or_default();
        if group == group_a {
            entry.0.push(number);
        } else {
            entry.1.push(number);
        }
    }
    sides
        .into_iter()
        .filter_map(|(value, (a, b))| {
            let (a, b) = (spread(&a)?, spread(&b)?);
            Some((value.to_string(), a.median, b.median))
        })
        .collect()
}

/// The fewest differing pairs for the exact two-sided test to reach the significance level. With
/// n differing pairs the smallest p-value is 2 / 2^n, which is above 0.05 for n below 6, so with
/// fewer the test can show nothing and a comparison refuses (ADR 3e7w).
pub const MIN_DIFFERING: usize = 6;

/// Exclusions for one group, counted in the order shown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exclusions {
    /// Failed runs removed by the failure policy.
    pub failed: usize,
    /// Remaining runs without the pairing condition.
    pub missing_key: usize,
    /// Keyed runs without the requested observation.
    pub missing_observation: usize,
    /// Distinct usable keys absent from the other side.
    pub unmatched: usize,
}

/// A checked comparison, including the observations that did not contribute.
#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    /// The signed-rank result for matched cases.
    pub test: Paired,
    /// The common unit of the paired differences.
    pub unit: String,
    /// Direction shared by the selected observations.
    pub direction: Direction,
    /// Matched cases with a nonzero difference.
    pub differing: usize,
    /// Exclusions from the first group.
    pub a: Exclusions,
    /// Exclusions from the second group.
    pub b: Exclusions,
}

/// Validate the selected numeric observations and require enough differing pairs
/// for the exact test to have a chance to detect a difference.
pub fn analyse(
    runs: &[Run],
    observation: &str,
    a: &str,
    b: &str,
    key: &str,
    include_failed: bool,
) -> Result<Analysis, PairingError> {
    if a == b {
        return Err(PairingError::SameGroup(a.to_string()));
    }
    let mut seen = [false, false];
    let mut known_groups = BTreeSet::new();
    let mut excluded = [Exclusions::default(), Exclusions::default()];
    let mut side_meta: [Option<(&str, Direction)>; 2] = [None, None];
    let mut side_error: [Option<PairingError>; 2] = [None, None];
    let mut side_b_err_before_meta = false;
    let mut sides: BTreeMap<&str, (Vec<f64>, Vec<f64>)> = BTreeMap::new();
    for run in runs {
        if let Some(group) = run.data.group.as_deref() {
            known_groups.insert(group);
        }
        let (side, group) = match run.data.group.as_deref() {
            Some(group) if group == a => (0usize, a),
            Some(group) if group == b => (1usize, b),
            _ => continue,
        };
        seen[side] = true;
        if !include_failed && run.is_failed() {
            excluded[side].failed += 1;
            continue;
        }
        let Some(case) = run.data.conditions.get(key) else {
            excluded[side].missing_key += 1;
            continue;
        };
        let Some(found) = run.data.observations.iter().find(|o| o.name == observation) else {
            excluded[side].missing_observation += 1;
            continue;
        };
        let Value::Number {
            value,
            unit,
            better,
        } = &found.value
        else {
            if side_error[side].is_none() {
                if side == 1 && side_meta[1].is_none() {
                    side_b_err_before_meta = true;
                }
                side_error[side] = Some(PairingError::NotNumeric {
                    observation: observation.to_string(),
                    group: group.to_string(),
                    found: found.value.kind(),
                });
            }
            continue;
        };
        match side_meta[side] {
            None => side_meta[side] = Some((unit.as_str(), *better)),
            Some((prior_unit, prior_dir))
                if (prior_unit, prior_dir) != (unit.as_str(), *better) =>
            {
                if side_error[side].is_none() {
                    side_error[side] = Some(PairingError::InconsistentUnits {
                        observation: observation.to_string(),
                        a: a.to_string(),
                        b: b.to_string(),
                        detail: format!(
                            "group '{group}': '{prior_unit}' ({}) vs '{unit}' ({})",
                            prior_dir.name(),
                            better.name()
                        ),
                    });
                }
            }
            Some(_) => {}
        }
        let entry = sides.entry(case.as_str()).or_default();
        if side == 0 {
            entry.0.push(*value);
        } else {
            entry.1.push(*value);
        }
    }
    let known_vec = || known_groups.iter().map(|s| (*s).to_string()).collect();
    if !seen[0] {
        return Err(PairingError::UnknownGroup {
            group: a.to_string(),
            known: known_vec(),
        });
    }
    if let Some(err) = side_error[0].take() {
        return Err(err);
    }
    if !seen[1] {
        return Err(PairingError::UnknownGroup {
            group: b.to_string(),
            known: known_vec(),
        });
    }
    if side_b_err_before_meta {
        if let Some(err) = side_error[1].take() {
            return Err(err);
        }
    }
    if let (Some((unit_a, dir_a)), Some((unit_b, dir_b))) = (side_meta[0], side_meta[1]) {
        if (unit_a, dir_a) != (unit_b, dir_b) {
            return Err(PairingError::InconsistentUnits {
                observation: observation.to_string(),
                a: a.to_string(),
                b: b.to_string(),
                detail: format!(
                    "'{a}' has '{unit_a}' ({}) and '{b}' has '{unit_b}' ({})",
                    dir_a.name(),
                    dir_b.name()
                ),
            });
        }
    }
    if let Some(err) = side_error[1].take() {
        return Err(err);
    }
    let mut matched = Vec::new();
    for (value, (va, vb)) in sides {
        match (spread(&va), spread(&vb)) {
            (Some(sa), Some(sb)) => matched.push((value.to_string(), sa.median, sb.median)),
            (Some(_), None) => excluded[0].unmatched += 1,
            (None, Some(_)) => excluded[1].unmatched += 1,
            (None, None) => {}
        }
    }
    if matched.is_empty() {
        return Err(PairingError::NoSharedPairs {
            key: key.to_string(),
            observation: observation.to_string(),
            a: a.to_string(),
            b: b.to_string(),
        });
    }
    let differing = differing(&matched);
    if differing < MIN_DIFFERING {
        return Err(PairingError::TooFewDiffering {
            observation: observation.to_string(),
            a: a.to_string(),
            b: b.to_string(),
            key: key.to_string(),
            differing,
            required: MIN_DIFFERING,
        });
    }
    let (unit, direction) =
        side_meta[0]
            .or(side_meta[1])
            .ok_or_else(|| PairingError::NoSharedPairs {
                key: key.to_string(),
                observation: observation.to_string(),
                a: a.to_string(),
                b: b.to_string(),
            })?;
    let [a, b] = excluded;
    Ok(Analysis {
        test: checked_comparison(&matched, direction)?,
        unit: unit.to_string(),
        direction,
        differing,
        a,
        b,
    })
}

/// How many of the pairs have two different values.
pub fn differing(pairs: &[(String, f64, f64)]) -> usize {
    pairs.iter().filter(|(_, a, b)| a != b).count()
}

/// The paired comparison of the given pairs (from [`pairs`]), in the observation's `direction`.
/// `None` for empty input or when [`signed_rank_p`] refuses the differences.
pub fn compare_pairs(pairs: &[(String, f64, f64)], direction: Direction) -> Option<Paired> {
    if pairs.is_empty() {
        return None;
    }
    checked_comparison(pairs, direction).ok()
}

fn checked_comparison(
    pairs: &[(String, f64, f64)],
    direction: Direction,
) -> Result<Paired, SignedRankError> {
    let non_zero = differing(pairs);
    if non_zero > MAX_DIFFERING {
        return Err(SignedRankError::TooManyDiffering {
            differing: non_zero,
            limit: MAX_DIFFERING,
        });
    }
    let differences: Vec<f64> = pairs.iter().map(|(_, a, b)| b - a).collect();
    if differences.iter().any(|d| !d.is_finite()) {
        return Err(SignedRankError::NonFiniteDifference);
    }
    let median_difference = spread(&differences)
        .ok_or(SignedRankError::NonFiniteDifference)?
        .median;
    let p_value = signed_rank_p(&differences)?;
    let within_noise = p_value > SIGNIFICANCE;
    let better = if within_noise {
        None
    } else {
        better_for_delta(median_difference, direction)
    };
    Ok(Paired {
        pairs: pairs.len(),
        median_difference,
        p_value,
        within_noise,
        better,
    })
}

/// Largest supported number of nonzero differences in the exact test.
pub const MAX_DIFFERING: usize = 512;

/// The two-sided p-value of the Wilcoxon signed-rank test of `differences`, computed exactly over
/// every assignment of signs. Zero differences are dropped; tied magnitudes share their average
/// rank. With no differences left the test has nothing to say and the value is 1.
///
/// # Errors
/// Rejects nonfinite differences, more than [`MAX_DIFFERING`] nonzero differences,
/// or a distribution that cannot be allocated.
pub fn signed_rank_p(differences: &[f64]) -> Result<f64, SignedRankError> {
    if differences.iter().any(|d| !d.is_finite()) {
        return Err(SignedRankError::NonFiniteDifference);
    }
    let mut entries: Vec<(f64, bool)> = differences
        .iter()
        .filter(|d| **d != 0.0)
        .map(|d| (d.abs(), *d > 0.0))
        .collect();
    if entries.len() > MAX_DIFFERING {
        return Err(SignedRankError::TooManyDiffering {
            differing: entries.len(),
            limit: MAX_DIFFERING,
        });
    }
    if entries.is_empty() {
        return Ok(1.0);
    }
    entries.sort_by(|x, y| x.0.total_cmp(&y.0));
    let n = entries.len();
    // Doubled average ranks, so that every rank is an integer.
    let mut doubled = vec![0usize; n];
    let mut observed = 0usize;
    let mut start = 0;
    while start < n {
        let mut end = start;
        while end + 1 < n && entries[end + 1].0 == entries[start].0 {
            end += 1;
        }
        // Ranks start+1 ..= end+1; their average, doubled, is (start+1)+(end+1).
        let rank = (start + 1) + (end + 1);
        for (slot, &(_, positive)) in doubled[start..=end].iter_mut().zip(&entries[start..=end]) {
            *slot = rank;
            if positive {
                observed += rank;
            }
        }
        start = end + 1;
    }
    let total = n
        .checked_add(1)
        .and_then(|next| n.checked_mul(next))
        .ok_or(SignedRankError::Overflow)?;
    // `total = n * (n + 1)` is always even; the signed-rank distribution is exact-symmetric
    // around `total / 2`, even with ties.
    let half = total / 2;
    if observed == half {
        return Ok(1.0);
    }
    let lower_tail = observed.min(total - observed);
    let size = lower_tail.checked_add(1).ok_or(SignedRankError::Overflow)?;
    let mut distribution = Vec::new();
    distribution
        .try_reserve_exact(size)
        .map_err(|_| SignedRankError::AllocationFailed)?;
    distribution.resize(size, 0.0_f64);
    distribution[0] = 1.0;
    let mut reach = 0usize;
    for &rank in &doubled {
        reach = (reach + rank).min(lower_tail);
        for s in (rank..=reach).rev() {
            distribution[s] = 0.5 * (distribution[s] + distribution[s - rank]);
        }
        let prefix = rank.min(reach + 1);
        for slot in &mut distribution[..prefix] {
            *slot *= 0.5;
        }
    }
    let tail: f64 = distribution.iter().sum();
    Ok((2.0 * tail).min(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_boundary_counts_only_nonzero_finite_pairs() {
        let mut values = vec![1.0; MAX_DIFFERING];
        values.push(0.0);
        assert_eq!(signed_rank_p(&values), Ok(2.0_f64.powi(-511)));
        values.push(-1.0);
        assert!(signed_rank_p(&values).is_err());
        assert!(signed_rank_p(&[f64::NAN]).is_err());
    }

    #[test]
    fn every_difference_one_sided_gives_the_exact_probability() {
        // Five positive differences: 2 / 2^5 for the most extreme sums, both tails.
        assert!((signed_rank_p(&[1.0, 2.0, 3.0, 4.0, 5.0]).unwrap() - 0.0625).abs() < 1e-12);
        // Six of them: 2 / 2^6, below the limit.
        assert!(signed_rank_p(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]).unwrap() < SIGNIFICANCE);
    }

    #[test]
    fn mixed_differences_are_within_the_noise() {
        assert!(signed_rank_p(&[1.0, -2.0, 3.0, -4.0, 5.0, -6.0]).unwrap() > SIGNIFICANCE);
    }

    #[test]
    fn zero_differences_are_dropped_and_ties_share_ranks() {
        assert_eq!(signed_rank_p(&[0.0, 0.0]).unwrap(), 1.0);
        assert_eq!(
            signed_rank_p(&[2.0, 2.0, -2.0, 0.0]).unwrap(),
            signed_rank_p(&[2.0, 2.0, -2.0]).unwrap()
        );
    }

    #[test]
    fn a_consistent_pair_difference_is_beyond_the_noise_and_names_the_better_side() {
        let pairs: Vec<(String, f64, f64)> = (0..8)
            .map(|n| (format!("s{n}"), 100.0 + n as f64, 90.0 + n as f64))
            .collect();
        let paired = compare_pairs(&pairs, Direction::LowerIsBetter).unwrap();
        assert_eq!(paired.pairs, 8);
        assert!(!paired.within_noise);
        assert_eq!(paired.better, Some(Side::B));
        assert!(compare_pairs(&[], Direction::LowerIsBetter).is_none());
    }

    #[test]
    fn five_differing_pairs_can_never_be_beyond_the_noise() {
        let pairs: Vec<(String, f64, f64)> = (0..5)
            .map(|n| (format!("s{n}"), 100.0, 90.0 - n as f64))
            .collect();
        assert_eq!(differing(&pairs), 5);
        assert!(signed_rank_p(&[-10.0, -11.0, -12.0, -13.0, -14.0]).unwrap() > SIGNIFICANCE);
        assert_eq!(MIN_DIFFERING, 6);
        assert!(
            signed_rank_p(&[-10.0, -11.0, -12.0, -13.0, -14.0, -15.0]).unwrap() <= SIGNIFICANCE
        );
        let equal = vec![("s0".to_string(), 1.0, 1.0)];
        assert_eq!(differing(&equal), 0);
    }

    #[test]
    fn optimized_signed_rank_matches_reference_dp_across_cases() {
        fn reference_signed_rank_p(differences: &[f64]) -> f64 {
            let mut mags: Vec<f64> = differences
                .iter()
                .filter(|d| **d != 0.0)
                .map(|d| d.abs())
                .collect();
            if mags.is_empty() {
                return 1.0;
            }
            mags.sort_by(f64::total_cmp);
            let n = mags.len();
            let mut doubled = vec![0usize; n];
            let mut start = 0;
            while start < n {
                let mut end = start;
                while end + 1 < n && mags[end + 1] == mags[start] {
                    end += 1;
                }
                for slot in &mut doubled[start..=end] {
                    *slot = (start + 1) + (end + 1);
                }
                start = end + 1;
            }
            let total = n * (n + 1);
            let observed: usize = differences
                .iter()
                .filter(|d| **d != 0.0)
                .map(|d| {
                    let rank = doubled[mags.partition_point(|m| *m < d.abs())];
                    if *d > 0.0 {
                        rank
                    } else {
                        0
                    }
                })
                .sum();
            let mut dist = vec![0.0_f64; total + 1];
            dist[0] = 1.0;
            let mut reach = 0;
            for rank in &doubled {
                reach += rank;
                for s in (0..=reach).rev() {
                    let shifted = if s >= *rank { dist[s - rank] } else { 0.0 };
                    dist[s] = 0.5 * (dist[s] + shifted);
                }
            }
            let centre = total as f64 / 2.0;
            let distance = (observed as f64 - centre).abs();
            dist.iter()
                .enumerate()
                .filter(|(s, _)| (*s as f64 - centre).abs() >= distance - 1e-9)
                .map(|(_, p)| p)
                .sum::<f64>()
                .min(1.0)
        }

        let cases: Vec<Vec<f64>> = vec![
            vec![1.0, -1.0],
            vec![1.0, 2.0, -3.0],
            vec![2.0, 2.0, -2.0, 5.0, -5.0, 0.0],
            vec![1.0, -2.0, 3.0, -4.0, 5.0, -6.0, 7.0, -8.0],
            vec![-1.0, -2.0, -3.0, -4.0, -5.0, -6.0, -7.0],
            (1..=40)
                .map(|i| {
                    let v = ((i * 7) % 11 + 1) as f64;
                    if i % 3 == 0 {
                        -v
                    } else {
                        v
                    }
                })
                .collect(),
        ];
        for diffs in cases {
            let got = signed_rank_p(&diffs).unwrap();
            let want = reference_signed_rank_p(&diffs);
            assert!((got - want).abs() < 1e-12, "got={got} want={want}");
        }
    }
}
