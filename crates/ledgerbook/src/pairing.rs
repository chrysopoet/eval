//! Paired comparison of two groups (ADR 3e7w): the runs of the two groups are paired by the value of
//! one condition, and the differences of the pairs are tested. Pairing removes what the runs share
//! under that condition, such as one session or one case, from the noise of the comparison.

use std::collections::{BTreeMap, BTreeSet};

use crate::domain::{Direction, Run, Value};
use crate::summary::{spread, Side, SIGNIFICANCE};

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
        if !include_failed && failed(run) {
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

/// Whether a run failed: it has the observation `completed` and that is false.
fn failed(run: &Run) -> bool {
    run.data
        .observations
        .iter()
        .any(|o| o.name == "completed" && matches!(o.value, Value::Flag(false)))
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
) -> Result<Analysis, String> {
    if a == b {
        return Err(format!(
            "choose two different groups instead of '{a}' twice"
        ));
    }
    let mut metadata = None;
    let mut excluded = [Exclusions::default(), Exclusions::default()];
    let mut keys = [BTreeSet::new(), BTreeSet::new()];
    for (side, group) in [a, b].into_iter().enumerate() {
        let mut selected = runs
            .iter()
            .filter(|r| r.data.group.as_deref() == Some(group))
            .peekable();
        if selected.peek().is_none() {
            return Err(format!("unknown group '{group}' in the selection"));
        }
        let counts = &mut excluded[side];
        for run in selected {
            if !include_failed && failed(run) {
                counts.failed += 1;
                continue;
            }
            let Some(case) = run.data.conditions.get(key) else {
                counts.missing_key += 1;
                continue;
            };
            let Some(found) = run.data.observations.iter().find(|o| o.name == observation) else {
                counts.missing_observation += 1;
                continue;
            };
            let Value::Number { unit, better, .. } = &found.value else {
                return Err(format!(
                    "'{observation}' must be numeric in group '{group}'"
                ));
            };
            if metadata.is_some_and(|prior| prior != (unit, *better)) {
                return Err(format!(
                    "'{observation}' has inconsistent units or directions in '{a}' and '{b}'"
                ));
            }
            metadata = Some((unit, *better));
            keys[side].insert(case);
        }
    }
    let matched = pairs(runs, observation, a, b, key, include_failed);
    if matched.is_empty() {
        return Err(format!(
            "no shared usable '{key}' for '{observation}' in '{a}' and '{b}'"
        ));
    }
    for (counts, values) in excluded.iter_mut().zip(keys) {
        counts.unmatched = values.len() - matched.len();
    }
    let differing = differing(&matched);
    if differing < MIN_DIFFERING {
        return Err(format!("only {differing} pairs of '{a}' and '{b}' by '{key}' differ for '{observation}'; the paired test needs at least {MIN_DIFFERING}"));
    }
    let (unit, direction) = metadata.ok_or("no numeric observations")?;
    let [a, b] = excluded;
    Ok(Analysis {
        test: checked_comparison(&matched, direction)?,
        unit: unit.clone(),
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
    checked_comparison(pairs, direction).ok()
}

fn checked_comparison(
    pairs: &[(String, f64, f64)],
    direction: Direction,
) -> Result<Paired, &'static str> {
    if differing(pairs) > MAX_DIFFERING {
        return Err("the exact signed-rank test supports at most 512 nonzero differences");
    }
    let differences: Vec<f64> = pairs.iter().map(|(_, a, b)| b - a).collect();
    let median_difference = spread(&differences).ok_or("no matched pairs")?.median;
    let p_value = signed_rank_p(&differences)?;
    let within_noise = p_value > SIGNIFICANCE;
    let better = if within_noise || median_difference == 0.0 {
        None
    } else {
        let b_is_higher = median_difference > 0.0;
        match direction {
            Direction::NoPreference => None,
            Direction::HigherIsBetter => Some(if b_is_higher { Side::B } else { Side::A }),
            Direction::LowerIsBetter => Some(if b_is_higher { Side::A } else { Side::B }),
        }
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
pub fn signed_rank_p(differences: &[f64]) -> Result<f64, &'static str> {
    if differences.iter().any(|d| !d.is_finite()) {
        return Err("the exact signed-rank test requires finite differences");
    }
    let count = differences.iter().filter(|d| **d != 0.0).count();
    if count > MAX_DIFFERING {
        return Err("the exact signed-rank test supports at most 512 nonzero differences");
    }
    let mut magnitudes: Vec<f64> = differences
        .iter()
        .filter(|d| **d != 0.0)
        .map(|d| d.abs())
        .collect();
    if magnitudes.is_empty() {
        return Ok(1.0);
    }
    magnitudes.sort_by(f64::total_cmp);
    let n = magnitudes.len();
    // Doubled average ranks, so that every rank is an integer.
    let mut doubled = vec![0usize; n];
    let mut start = 0;
    while start < n {
        let mut end = start;
        while end + 1 < n && magnitudes[end + 1] == magnitudes[start] {
            end += 1;
        }
        // Ranks start+1 ..= end+1; their average, doubled, is (start+1)+(end+1).
        for slot in &mut doubled[start..=end] {
            *slot = (start + 1) + (end + 1);
        }
        start = end + 1;
    }
    let total = n
        .checked_add(1)
        .and_then(|next| n.checked_mul(next))
        .ok_or("rank sum overflow")?;
    let observed: usize = differences
        .iter()
        .filter(|d| **d != 0.0)
        .map(|d| {
            let rank = doubled[magnitudes.partition_point(|m| *m < d.abs())];
            if *d > 0.0 {
                rank
            } else {
                0
            }
        })
        .sum();
    // Probability of each sum of positive doubled ranks, when each sign is equally likely.
    let size = total.checked_add(1).ok_or("rank distribution overflow")?;
    let mut distribution = Vec::new();
    distribution
        .try_reserve_exact(size)
        .map_err(|_| "cannot allocate rank distribution")?;
    distribution.resize(size, 0.0_f64);
    distribution[0] = 1.0;
    let mut reach = 0;
    for rank in &doubled {
        reach += rank;
        for s in (0..=reach).rev() {
            let shifted = if s >= *rank {
                distribution[s - rank]
            } else {
                0.0
            };
            distribution[s] = 0.5 * (distribution[s] + shifted);
        }
    }
    let centre = total as f64 / 2.0;
    let distance = (observed as f64 - centre).abs();
    let p: f64 = distribution
        .iter()
        .enumerate()
        .filter(|(s, _)| (*s as f64 - centre).abs() >= distance - 1e-9)
        .map(|(_, p)| p)
        .sum();
    Ok(p.min(1.0))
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
}
