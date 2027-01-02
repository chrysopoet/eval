use std::fmt;

use super::PowerSource;

/// Errors returned when an LLM-serving sanity, needle, power, or neighboring-control gate fails.
#[derive(Debug, Clone, PartialEq)]
pub enum ServingGateError {
    /// A configuration or input parameter was invalid (for example, out-of-range depth or threshold).
    InvalidPolicy(String),
    /// The underlying request failed with a transport error or non-2xx HTTP status.
    RequestFailed {
        /// Human-readable cause (status code or transport error).
        detail: String,
    },
    /// The completion text was empty or whitespace-only.
    EmptyResponse,
    /// The response produced fewer completion tokens than required.
    TooFewCompletionTokens {
        /// Observed completion tokens.
        observed: u64,
        /// Minimum required completion tokens.
        minimum: u64,
    },
    /// The server reported a rejected or truncated `finish_reason` (such as `"length"`).
    TruncatedResponse {
        /// The `finish_reason` reported by the server.
        finish_reason: String,
    },
    /// The policy required an explicit `finish_reason`, but the server omitted it.
    MissingFinishReason,
    /// The completion entered a repeated-shingle output loop.
    ShingleLoopDetected {
        /// Kind of loop detected (`"word_shingle_count"`, `"word_shingle_ratio"`, or `"char_shingle_count"`).
        kind: &'static str,
        /// Maximum repetition count observed for a single shingle.
        max_occurrences: usize,
        /// Fraction of shingles that repeated an earlier shingle (`0.0..=1.0`).
        repeated_ratio: f64,
        /// Representative repeating shingle excerpt.
        sample: String,
    },
    /// One or more needle retrieval depths failed to return the exact expected code.
    NeedleRetrievalFailed {
        /// Number of depths that passed.
        passed: usize,
        /// Total number of depths graded.
        total: usize,
        /// Minimum required passing depths.
        required: usize,
        /// Depth indices that failed retrieval.
        failed_depths: Vec<usize>,
    },
    /// No power-source telemetry snapshots were supplied while AC enforcement was active.
    MissingPowerTelemetry,
    /// A power snapshot reported battery or UPS power instead of AC.
    BatteryConfounder {
        /// Snapshot index within the measurement sequence.
        index: usize,
        /// Observed power source.
        source: PowerSource,
    },
    /// A power snapshot reported an unknown power source while `allow_unknown` was `false`.
    UnknownPowerSource {
        /// Snapshot index within the measurement sequence.
        index: usize,
    },
    /// The host transitioned between power sources during the measurement window.
    PowerSourceTransition {
        /// Previous power source.
        from: PowerSource,
        /// New power source.
        to: PowerSource,
        /// Snapshot index where the transition occurred.
        at_index: usize,
    },
    /// The host reported a rejected thermal throttling state during the measurement window.
    ThermalConfounder {
        /// Snapshot index where the thermal state was observed.
        index: usize,
        /// Reported thermal state string.
        state: String,
    },
    /// A `control -> candidate -> control` triad was not strictly serialized in time.
    NonSerializedTriad {
        /// Human-readable timestamp ordering violation.
        detail: String,
    },
    /// A required metric was missing or non-finite in one of the triad snapshots.
    MissingOrInvalidMetric {
        /// Snapshot label (`"control_before"`, `"candidate"`, or `"control_after"`).
        snapshot: String,
        /// Metric name.
        metric: String,
    },
    /// Drift between `control_before` and `control_after` exceeded the configured cap.
    ControlDriftExceeded {
        /// Metric whose neighboring controls drifted.
        metric: String,
        /// Value in `control_before`.
        before: f64,
        /// Value in `control_after`.
        after: f64,
        /// Observed absolute drift percentage relative to `control_before`.
        drift_pct: f64,
        /// Configured maximum permitted drift percentage.
        max_drift_pct: f64,
    },
    /// The candidate did not achieve the required improvement on the primary metric.
    InsufficientPrimaryGain {
        /// Primary metric name.
        metric: String,
        /// Neighboring control midpoint baseline.
        baseline: f64,
        /// Candidate value.
        candidate: f64,
        /// Observed improvement percentage (positive = better, negative = worse).
        improvement_pct: f64,
        /// Minimum required improvement percentage.
        required_pct: f64,
        /// Whether failure was caused by not beating both individual neighboring controls.
        beat_both_controls: bool,
    },
    /// A secondary metric regressed beyond its configured percentage cap.
    SecondaryMetricRegression {
        /// Secondary metric name.
        metric: String,
        /// Neighboring control baseline used for comparison.
        baseline: f64,
        /// Candidate value.
        candidate: f64,
        /// Observed regression percentage (positive means worse than baseline).
        regression_pct: f64,
        /// Configured maximum allowed regression percentage.
        max_regression_pct: f64,
    },
}

impl fmt::Display for ServingGateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPolicy(msg) => write!(f, "invalid serving gate policy: {msg}"),
            Self::RequestFailed { detail } => {
                write!(f, "LLM request failed sanity gate: {detail}")
            }
            Self::EmptyResponse => write!(f, "LLM completion was empty"),
            Self::TooFewCompletionTokens { observed, minimum } => write!(
                f,
                "completion produced {observed} token(s), below minimum {minimum}"
            ),
            Self::TruncatedResponse { finish_reason } => {
                write!(
                    f,
                    "LLM response terminated with rejected finish_reason '{finish_reason}'"
                )
            }
            Self::MissingFinishReason => {
                write!(f, "LLM response omitted required finish_reason")
            }
            Self::ShingleLoopDetected {
                kind,
                max_occurrences,
                repeated_ratio,
                sample,
            } => write!(
                f,
                "output repetition loop detected ({kind}: max_occurrences={max_occurrences}, repeated_ratio={repeated_ratio:.3}, sample='{sample}')"
            ),
            Self::NeedleRetrievalFailed {
                passed,
                total,
                required,
                failed_depths,
            } => write!(
                f,
                "needle retrieval gate failed: {passed}/{total} depths passed (required {required}; failed depths: {failed_depths:?})"
            ),
            Self::MissingPowerTelemetry => {
                write!(
                    f,
                    "power-source gate refused run: no power snapshots provided"
                )
            }
            Self::BatteryConfounder { index, source } => write!(
                f,
                "power-source confounder at snapshot {index}: running on {source:?} instead of AC"
            ),
            Self::UnknownPowerSource { index } => write!(
                f,
                "power-source gate refused unknown power state at snapshot {index}"
            ),
            Self::PowerSourceTransition {
                from,
                to,
                at_index,
            } => write!(
                f,
                "power-source transitioned from {from:?} to {to:?} at snapshot {at_index}"
            ),
            Self::ThermalConfounder { index, state } => write!(
                f,
                "thermal confounder at snapshot {index}: rejected thermal state '{state}'"
            ),
            Self::NonSerializedTriad { detail } => {
                write!(f, "neighboring-control triad is not serialized: {detail}")
            }
            Self::MissingOrInvalidMetric { snapshot, metric } => write!(
                f,
                "metric '{metric}' missing or non-finite in triad snapshot '{snapshot}'"
            ),
            Self::ControlDriftExceeded {
                metric,
                before,
                after,
                drift_pct,
                max_drift_pct,
            } => write!(
                f,
                "neighboring-control drift exceeded cap on '{metric}': before={before:.4}, after={after:.4} (drift={drift_pct:.2}% > max={max_drift_pct:.2}%)"
            ),
            Self::InsufficientPrimaryGain {
                metric,
                baseline,
                candidate,
                improvement_pct,
                required_pct,
                beat_both_controls,
            } => write!(
                f,
                "candidate failed primary gate on '{metric}': baseline={baseline:.4}, candidate={candidate:.4}, gain={improvement_pct:.2}% (required >= {required_pct:.2}%, beat_both_controls={beat_both_controls})"
            ),
            Self::SecondaryMetricRegression {
                metric,
                baseline,
                candidate,
                regression_pct,
                max_regression_pct,
            } => write!(
                f,
                "secondary metric '{metric}' regressed beyond cap: baseline={baseline:.4}, candidate={candidate:.4} (regression={regression_pct:.2}% > max={max_regression_pct:.2}%)"
            ),
        }
    }
}

impl std::error::Error for ServingGateError {}
