//! Spreads, prediction error transforms, and Newcombe-Wilson pass-rate intervals.

use crate::error::SummaryError;

use super::super::FlagSummary;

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
