use std::collections::BTreeMap;

use crate::domain::{Conditions, Direction, Observation, RunData, COMPLETED};
use crate::serving::{flag, number};
use crate::workflow::BATCH;

use super::ServingGateError;

/// Secondary-metric regression cap evaluated alongside the primary metric in a neighboring triad.
#[derive(Debug, Clone, PartialEq)]
pub struct SecondaryMetricCap {
    /// Metric name (must be present in `control_before`, `candidate`, and `control_after`).
    pub name: String,
    /// Optimization direction (`HigherIsBetter` or `LowerIsBetter`).
    pub direction: Direction,
    /// Maximum allowed regression percentage (for example `3.0` for `<= 3%` regression).
    pub max_regression_pct: f64,
}

impl SecondaryMetricCap {
    /// Creates a secondary-metric regression cap.
    pub fn new(name: impl Into<String>, direction: Direction, max_regression_pct: f64) -> Self {
        Self {
            name: name.into(),
            direction,
            max_regression_pct,
        }
    }
}

/// Policy for serialized `control_before -> candidate -> control_after` neighboring acceptance.
#[derive(Debug, Clone, PartialEq)]
pub struct NeighborTriadPolicy {
    /// Primary metric expected to improve.
    pub primary_metric: String,
    /// Direction of improvement for `primary_metric`.
    pub primary_direction: Direction,
    /// Minimum required primary improvement percentage relative to the neighboring control midpoint.
    pub min_primary_improvement_pct: f64,
    /// Maximum allowed drift percentage between `control_before` and `control_after` (default `3.0%`).
    pub max_control_drift_pct: f64,
    /// Require the candidate to beat BOTH `control_before` and `control_after` individually (default `true`).
    pub require_beat_both_controls: bool,
    /// Secondary metrics that must not regress past their configured caps.
    pub secondary_caps: Vec<SecondaryMetricCap>,
}

impl NeighborTriadPolicy {
    /// Creates a policy with `max_control_drift_pct = 3.0%` and `require_beat_both_controls = true`.
    pub fn new(
        primary_metric: impl Into<String>,
        primary_direction: Direction,
        min_primary_improvement_pct: f64,
    ) -> Self {
        Self {
            primary_metric: primary_metric.into(),
            primary_direction,
            min_primary_improvement_pct,
            max_control_drift_pct: 3.0,
            require_beat_both_controls: true,
            secondary_caps: Vec::new(),
        }
    }

    /// Sets the maximum allowed control-to-control drift percentage.
    pub fn with_max_control_drift_pct(mut self, max_control_drift_pct: f64) -> Self {
        self.max_control_drift_pct = max_control_drift_pct;
        self
    }

    /// Appends a secondary-metric regression cap.
    pub fn with_secondary_cap(mut self, cap: SecondaryMetricCap) -> Self {
        self.secondary_caps.push(cap);
        self
    }

    /// Validates policy fields.
    pub fn validate(&self) -> Result<(), ServingGateError> {
        if self.primary_metric.trim().is_empty() {
            return Err(ServingGateError::InvalidPolicy(
                "primary_metric must not be empty".into(),
            ));
        }
        if self.primary_direction == Direction::NoPreference {
            return Err(ServingGateError::InvalidPolicy(
                "primary_direction must be HigherIsBetter or LowerIsBetter".into(),
            ));
        }
        if !self.min_primary_improvement_pct.is_finite() || self.min_primary_improvement_pct < 0.0 {
            return Err(ServingGateError::InvalidPolicy(
                "min_primary_improvement_pct must be finite and >= 0".into(),
            ));
        }
        if !self.max_control_drift_pct.is_finite() || self.max_control_drift_pct < 0.0 {
            return Err(ServingGateError::InvalidPolicy(
                "max_control_drift_pct must be finite and >= 0".into(),
            ));
        }
        for cap in &self.secondary_caps {
            if cap.name.trim().is_empty() {
                return Err(ServingGateError::InvalidPolicy(
                    "secondary cap metric name must not be empty".into(),
                ));
            }
            if cap.direction == Direction::NoPreference {
                return Err(ServingGateError::InvalidPolicy(format!(
                    "secondary cap '{}' must use HigherIsBetter or LowerIsBetter",
                    cap.name
                )));
            }
            if !cap.max_regression_pct.is_finite() || cap.max_regression_pct < 0.0 {
                return Err(ServingGateError::InvalidPolicy(format!(
                    "secondary cap '{}' max_regression_pct must be finite and >= 0",
                    cap.name
                )));
            }
        }
        Ok(())
    }
}

/// One serialized measurement phase (`control_before`, `candidate`, or `control_after`).
#[derive(Debug, Clone, PartialEq)]
pub struct TriadSnapshot {
    /// Human-readable label for diagnostics.
    pub label: String,
    /// Phase start timestamp in epoch milliseconds.
    pub started_at_ms: i64,
    /// Phase finish timestamp in epoch milliseconds.
    pub finished_at_ms: i64,
    /// Aggregated numeric metric values (e.g. medians) for this phase.
    pub metrics: BTreeMap<String, f64>,
}

impl TriadSnapshot {
    /// Creates a snapshot spanning `[started_at_ms, finished_at_ms]`.
    pub fn new(label: impl Into<String>, started_at_ms: i64, finished_at_ms: i64) -> Self {
        Self {
            label: label.into(),
            started_at_ms,
            finished_at_ms,
            metrics: BTreeMap::new(),
        }
    }

    /// Inserts a numeric metric value.
    pub fn with_metric(mut self, name: impl Into<String>, value: f64) -> Self {
        self.metrics.insert(name.into(), value);
        self
    }
}

/// Serialized `control_before -> candidate -> control_after` measurement triad.
#[derive(Debug, Clone, PartialEq)]
pub struct NeighborTriad {
    /// Baseline control run executed strictly before the candidate.
    pub control_before: TriadSnapshot,
    /// Candidate configuration run executed between the two controls.
    pub candidate: TriadSnapshot,
    /// Post-candidate baseline control run executed strictly after the candidate.
    pub control_after: TriadSnapshot,
}

/// Per-metric evaluation summary produced by [`evaluate_neighbor_triad`].
#[derive(Debug, Clone, PartialEq)]
pub struct MetricTriadOutcome {
    /// Metric name.
    pub name: String,
    /// Value observed in `control_before`.
    pub control_before: f64,
    /// Value observed in `control_after`.
    pub control_after: f64,
    /// Neighboring control midpoint `(before + after) / 2`.
    pub baseline_midpoint: f64,
    /// Candidate value.
    pub candidate: f64,
    /// Absolute control drift percentage between `control_before` and `control_after`.
    pub control_drift_pct: f64,
    /// Candidate improvement percentage relative to `baseline_midpoint` (positive = better, negative = regression).
    pub improvement_pct: f64,
}

/// Accepted verdict returned by [`evaluate_neighbor_triad`].
#[derive(Debug, Clone, PartialEq)]
pub struct NeighborTriadVerdict {
    /// Primary metric outcome.
    pub primary: MetricTriadOutcome,
    /// Secondary metric outcomes, in policy order.
    pub secondary: Vec<MetricTriadOutcome>,
    /// Maximum control drift percentage observed across primary and secondary metrics.
    pub max_observed_drift_pct: f64,
    /// Worst secondary-metric regression percentage (0.0 if none regressed).
    pub max_secondary_regression_pct: f64,
}

impl NeighborTriadVerdict {
    /// Emits `poet-eval` observations for storing triad acceptance verdicts in SQLite batches.
    pub fn to_observations(&self) -> Vec<Observation> {
        vec![
            flag(COMPLETED, true),
            flag("triad_accepted", true),
            number(
                "primary_improvement_pct",
                self.primary.improvement_pct,
                "percent",
                Direction::HigherIsBetter,
            ),
            number(
                "max_control_drift_pct",
                self.max_observed_drift_pct,
                "percent",
                Direction::LowerIsBetter,
            ),
            number(
                "max_secondary_regression_pct",
                self.max_secondary_regression_pct,
                "percent",
                Direction::LowerIsBetter,
            ),
        ]
    }

    /// Builds a validated [`RunData`] record ready for [`crate::store::record`].
    pub fn to_run_data(
        &self,
        measurement: impl Into<String>,
        group: Option<String>,
        batch: impl Into<String>,
        recorded_at_ms: i64,
        extra_conditions: Conditions,
    ) -> RunData {
        let mut conditions = extra_conditions;
        conditions.insert(BATCH.to_string(), batch.into());
        RunData {
            measurement: measurement.into(),
            group,
            recorded_at_ms,
            conditions,
            observations: self.to_observations(),
            raw: None,
        }
    }
}

/// Evaluates a serialized `control_before -> candidate -> control_after` triad against control
/// drift caps, primary improvement requirements, and secondary-metric regression caps.
pub fn evaluate_neighbor_triad(
    triad: &NeighborTriad,
    policy: &NeighborTriadPolicy,
) -> Result<NeighborTriadVerdict, ServingGateError> {
    policy.validate()?;
    validate_triad_serialization(triad)?;

    let primary = evaluate_metric_triad(
        triad,
        &policy.primary_metric,
        policy.primary_direction,
        policy.max_control_drift_pct,
    )?;

    let beat_before = is_better(
        primary.candidate,
        primary.control_before,
        policy.primary_direction,
    );
    let beat_after = is_better(
        primary.candidate,
        primary.control_after,
        policy.primary_direction,
    );
    let beat_both = beat_before && beat_after;
    if primary.improvement_pct < policy.min_primary_improvement_pct
        || (policy.require_beat_both_controls && !beat_both)
    {
        return Err(ServingGateError::InsufficientPrimaryGain {
            metric: primary.name,
            baseline: primary.baseline_midpoint,
            candidate: primary.candidate,
            improvement_pct: primary.improvement_pct,
            required_pct: policy.min_primary_improvement_pct,
            beat_both_controls: beat_both,
        });
    }

    let mut max_drift = primary.control_drift_pct;
    let mut max_sec_regression = 0.0f64;
    let mut secondary = Vec::with_capacity(policy.secondary_caps.len());

    for cap in &policy.secondary_caps {
        let outcome = evaluate_metric_triad(
            triad,
            &cap.name,
            cap.direction,
            policy.max_control_drift_pct,
        )?;
        max_drift = max_drift.max(outcome.control_drift_pct);
        let regression_pct = (-outcome.improvement_pct).max(0.0);
        if regression_pct > cap.max_regression_pct {
            return Err(ServingGateError::SecondaryMetricRegression {
                metric: outcome.name,
                baseline: outcome.baseline_midpoint,
                candidate: outcome.candidate,
                regression_pct,
                max_regression_pct: cap.max_regression_pct,
            });
        }
        max_sec_regression = max_sec_regression.max(regression_pct);
        secondary.push(outcome);
    }

    Ok(NeighborTriadVerdict {
        primary,
        secondary,
        max_observed_drift_pct: max_drift,
        max_secondary_regression_pct: max_sec_regression,
    })
}

fn validate_triad_serialization(triad: &NeighborTriad) -> Result<(), ServingGateError> {
    if triad.control_before.finished_at_ms < triad.control_before.started_at_ms {
        return Err(ServingGateError::NonSerializedTriad {
            detail: "control_before finished before it started".into(),
        });
    }
    if triad.candidate.finished_at_ms < triad.candidate.started_at_ms {
        return Err(ServingGateError::NonSerializedTriad {
            detail: "candidate finished before it started".into(),
        });
    }
    if triad.control_after.finished_at_ms < triad.control_after.started_at_ms {
        return Err(ServingGateError::NonSerializedTriad {
            detail: "control_after finished before it started".into(),
        });
    }
    if triad.candidate.started_at_ms < triad.control_before.finished_at_ms {
        return Err(ServingGateError::NonSerializedTriad {
            detail: format!(
                "candidate started at {} before control_before finished at {}",
                triad.candidate.started_at_ms, triad.control_before.finished_at_ms
            ),
        });
    }
    if triad.control_after.started_at_ms < triad.candidate.finished_at_ms {
        return Err(ServingGateError::NonSerializedTriad {
            detail: format!(
                "control_after started at {} before candidate finished at {}",
                triad.control_after.started_at_ms, triad.candidate.finished_at_ms
            ),
        });
    }
    Ok(())
}

fn evaluate_metric_triad(
    triad: &NeighborTriad,
    metric: &str,
    direction: Direction,
    max_control_drift_pct: f64,
) -> Result<MetricTriadOutcome, ServingGateError> {
    let before = get_finite_metric(&triad.control_before, "control_before", metric)?;
    let candidate = get_finite_metric(&triad.candidate, "candidate", metric)?;
    let after = get_finite_metric(&triad.control_after, "control_after", metric)?;

    let drift_pct = relative_pct_diff(before, after);
    if drift_pct > max_control_drift_pct {
        return Err(ServingGateError::ControlDriftExceeded {
            metric: metric.to_string(),
            before,
            after,
            drift_pct,
            max_drift_pct: max_control_drift_pct,
        });
    }

    let midpoint = (before + after) * 0.5;
    let improvement_pct = directional_improvement_pct(midpoint, candidate, direction);
    Ok(MetricTriadOutcome {
        name: metric.to_string(),
        control_before: before,
        control_after: after,
        baseline_midpoint: midpoint,
        candidate,
        control_drift_pct: drift_pct,
        improvement_pct,
    })
}

fn get_finite_metric(
    snap: &TriadSnapshot,
    role: &str,
    metric: &str,
) -> Result<f64, ServingGateError> {
    match snap.metrics.get(metric).copied() {
        Some(v) if v.is_finite() => Ok(v),
        _ => Err(ServingGateError::MissingOrInvalidMetric {
            snapshot: role.to_string(),
            metric: metric.to_string(),
        }),
    }
}

fn relative_pct_diff(reference: f64, other: f64) -> f64 {
    let denom = reference.abs();
    if denom < f64::EPSILON {
        if (other - reference).abs() < f64::EPSILON {
            0.0
        } else {
            100.0
        }
    } else {
        ((other - reference).abs() / denom) * 100.0
    }
}

fn directional_improvement_pct(baseline: f64, candidate: f64, direction: Direction) -> f64 {
    let denom = baseline.abs();
    let delta = match direction {
        Direction::HigherIsBetter => candidate - baseline,
        Direction::LowerIsBetter => baseline - candidate,
        Direction::NoPreference => 0.0,
    };
    if denom < f64::EPSILON {
        if delta.abs() < f64::EPSILON {
            0.0
        } else if delta > 0.0 {
            100.0
        } else {
            -100.0
        }
    } else {
        (delta / denom) * 100.0
    }
}

fn is_better(candidate: f64, control: f64, direction: Direction) -> bool {
    match direction {
        Direction::HigherIsBetter => candidate > control,
        Direction::LowerIsBetter => candidate < control,
        Direction::NoPreference => true,
    }
}
