//! Exact Fisher test and Mann-Whitney rank test (exact DP and asymptotic normal approximation).

/// The p-value at or below which two shares of true are said to differ (ADR dz8c). It is
/// benchstat's default, and has no setting.
pub const SIGNIFICANCE: f64 = 0.05;

/// The work, in table cells, up to which `rank_test` counts exactly: 50 runs against 50 fit.
pub(super) const EXACT_WORK: usize = 100_000_000;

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
pub(super) fn rank_test_within(a: &[f64], b: &[f64], exact_work: usize) -> f64 {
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
