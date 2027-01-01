//! Serialized timer verification and code-layout sensitivity controls for microbenchmarks.
//!
//! Grounded on `materith/cpu/timing-ooo-harness` (`0ebb3b2`) and
//! `cr8ops/cr8check/bench-serialization-and-layout-controls` (`f2a3411`), this module provides
//! pure, zero-dependency protocol helpers that:
//!
//! 1. Verify monotonic serialized timer samples (`SeqCst` fence + `black_box`) and fail closed on
//!    any clock inversion or unserialized under-measurement.
//! 2. Represent compiler optimization and binary code-layout metadata as standard `poet-eval`
//!    string condition pairs without altering existing JSON schemas.
//! 3. Guard small claimed speedups against code-layout alignment jitter (e.g. `64 B` loop-entry
//!    swings of `+10.1%` on Apple M5 Pro Super cores and `+17.9%` on Performance cores vs
//!    `<=1.0%` `-O2`/`-O3` delta).

#![forbid(unsafe_code)]

use std::fmt;
use std::hint::black_box;
use std::sync::atomic::{fence, Ordering};
use std::time::Instant;

/// Calibrated Apple M5 Pro Super-core `64 B` loop-entry alignment jitter ceiling (`+10.1%`,
/// `materith/cpu/timing-ooo-harness`).
pub const APPLE_M5_PRO_SUPER_ALIGNMENT_FLOOR_PCT: f64 = 10.1;

/// Calibrated Apple M5 Pro Performance-core `64 B` loop-entry alignment jitter ceiling (`+17.9%`,
/// `materith/cpu/timing-ooo-harness`).
pub const APPLE_M5_PRO_PERF_ALIGNMENT_FLOOR_PCT: f64 = 17.9;

/// Calibrated `-O2` vs `-O3` noise floor (`1.0%`, `materith/cpu/timing-ooo-harness`).
pub const OPT_LEVEL_DELTA_FLOOR_PCT: f64 = 1.0;

/// Clock source recorded alongside serialized timer verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerClockSource {
    /// ARM64 `cntvct_el0` serialized with `isb`.
    CntvctEl0Isb,
    /// x86-64 `rdtsc` serialized with `lfence`.
    RdtscLfence,
    /// macOS `mach_absolute_time` via `std::time::Instant` + `SeqCst` fence.
    MachAbsoluteTime,
    /// Linux `CLOCK_MONOTONIC` via `std::time::Instant` + `SeqCst` fence.
    ClockMonotonic,
    /// Windows `QueryPerformanceCounter` via `std::time::Instant` + `SeqCst` fence.
    QueryPerformanceCounter,
}

impl TimerClockSource {
    /// Returns the default clock source backing `std::time::Instant` on the current target OS.
    #[must_use]
    pub const fn platform_default() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MachAbsoluteTime
        }
        #[cfg(target_os = "linux")]
        {
            Self::ClockMonotonic
        }
        #[cfg(target_os = "windows")]
        {
            Self::QueryPerformanceCounter
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            Self::ClockMonotonic
        }
    }

    /// Stable machine-readable identifier for `poet-eval` run conditions.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CntvctEl0Isb => "cntvct_el0_isb",
            Self::RdtscLfence => "rdtsc_lfence",
            Self::MachAbsoluteTime => "mach_absolute_time",
            Self::ClockMonotonic => "clock_monotonic",
            Self::QueryPerformanceCounter => "query_performance_counter",
        }
    }
}

/// Compiler optimization level recorded for binary layout metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptLevel {
    /// No optimization (`-O0`).
    O0,
    /// Basic optimization (`-O1`).
    O1,
    /// Standard release optimization (`-O2`).
    O2,
    /// Aggressive optimization (`-O3`).
    O3,
    /// Size optimization (`-Os`).
    Os,
    /// Aggressive size optimization (`-Oz`).
    Oz,
    /// Unspecified or custom optimization level.
    Unknown,
}

impl OptLevel {
    /// Stable string label suitable for condition maps.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::O0 => "O0",
            Self::O1 => "O1",
            Self::O2 => "O2",
            Self::O3 => "O3",
            Self::Os => "Os",
            Self::Oz => "Oz",
            Self::Unknown => "unknown",
        }
    }
}

/// Compiler and binary-layout metadata attached to microbenchmark runs via standard conditions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildLayoutMetadata {
    /// Compiler identity and version (e.g. `"rustc 1.87.0"` or `"Apple clang 21.0.0"`).
    pub compiler: String,
    /// Optimization flag used to build the benchmark binary.
    pub opt_level: OptLevel,
    /// Target triple (e.g. `"aarch64-apple-darwin"`).
    pub target: String,
    /// Layout perturbation seed (`0` for unperturbed baseline build).
    pub layout_seed: u64,
    /// Stable hex digest identifying the compiled binary or object layout.
    pub binary_digest: String,
}

impl BuildLayoutMetadata {
    /// Converts metadata into standard `(key, value)` condition pairs compatible with existing
    /// `poet-eval` JSON schemas.
    #[must_use]
    pub fn to_condition_pairs(&self) -> Vec<(&'static str, String)> {
        vec![
            ("build_compiler", self.compiler.clone()),
            ("build_opt_level", self.opt_level.as_str().to_string()),
            ("build_target", self.target.clone()),
            ("layout_seed", self.layout_seed.to_string()),
            ("binary_digest", self.binary_digest.clone()),
        ]
    }
}

/// Errors returned by serialized timer and layout-sensitivity controls.
#[derive(Debug, Clone, PartialEq)]
pub enum TimerError {
    /// Fewer than the minimum required samples were provided.
    InsufficientSamples {
        /// Number of samples received.
        got: usize,
        /// Minimum samples required.
        min: usize,
    },
    /// Timer observed one or more backward steps (non-monotonic clock or unserialized read).
    ClockInversion {
        /// Total backward steps observed across the sequence.
        inversions: usize,
        /// Index of the first inverting sample (`timestamps[first_index] < timestamps[first_index - 1]`).
        first_index: usize,
        /// Previous timestamp in nanoseconds.
        prev_ns: u64,
        /// Inverting timestamp in nanoseconds.
        next_ns: u64,
    },
    /// Timer samples were explicitly marked unserialized.
    UnserializedTimer,
    /// Unserialized elapsed measurement under-reported serialized work beyond the allowed ratio.
    UnserializedUnderMeasurement {
        /// Ratio `serialized_ns / unserialized_ns`.
        ratio: f64,
        /// Maximum tolerated ratio before rejecting the timer as unserialized.
        max_ratio: f64,
    },
    /// One or more numeric inputs were NaN, infinite, or out of domain.
    InvalidNumericInput(&'static str),
}

impl fmt::Display for TimerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InsufficientSamples { got, min } => {
                write!(f, "insufficient samples: got {got}, need at least {min}")
            }
            Self::ClockInversion {
                inversions,
                first_index,
                prev_ns,
                next_ns,
            } => write!(
                f,
                "timer_inversion: observed {inversions} backward step(s) (first at index {first_index}: {prev_ns} ns -> {next_ns} ns)"
            ),
            Self::UnserializedTimer => {
                write!(f, "timer_unserialized: timer samples are not serialized")
            }
            Self::UnserializedUnderMeasurement { ratio, max_ratio } => write!(
                f,
                "timer_unserialized: serialized/unserialized ratio {ratio:.2}x exceeds max {max_ratio:.2}x"
            ),
            Self::InvalidNumericInput(detail) => write!(f, "invalid numeric input: {detail}"),
        }
    }
}

impl std::error::Error for TimerError {}

/// Verified summary of a serialized timer monotonicity and resolution probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimerAudit {
    /// Clock source verified.
    pub clock_source: TimerClockSource,
    /// Whether samples were acquired with an explicit serialization fence.
    pub serialized: bool,
    /// Number of timestamp samples inspected.
    pub samples: usize,
    /// Number of backward steps observed (always `0` on `Ok`).
    pub inversions: usize,
    /// Smallest strictly positive step observed in nanoseconds (`0` if all consecutive reads
    /// landed in the same counter quantum).
    pub min_positive_step_ns: u64,
    /// Median non-negative step across adjacent samples in nanoseconds.
    pub median_step_ns: u64,
    /// Largest step across adjacent samples in nanoseconds.
    pub max_step_ns: u64,
}

impl TimerAudit {
    /// Converts this audit into standard `(key, value)` condition pairs compatible with existing
    /// `poet-eval` schemas.
    #[must_use]
    pub fn to_condition_pairs(&self) -> Vec<(&'static str, String)> {
        vec![
            ("timer_clock_source", self.clock_source.as_str().to_string()),
            ("timer_serialized", self.serialized.to_string()),
            ("timer_samples", self.samples.to_string()),
            ("timer_inversions", self.inversions.to_string()),
            (
                "timer_min_positive_step_ns",
                self.min_positive_step_ns.to_string(),
            ),
        ]
    }
}

/// Probes the host monotonic clock using `SeqCst` memory fences and `black_box` barriers.
///
/// Fails closed if `samples < 4` or if any clock inversion occurs.
pub fn probe_serialized_timer(samples: usize) -> Result<TimerAudit, TimerError> {
    if samples < 4 {
        return Err(TimerError::InsufficientSamples {
            got: samples,
            min: 4,
        });
    }
    let origin = Instant::now();
    let mut timestamps_ns = Vec::with_capacity(samples);
    let mut spin: u64 = 1;
    for i in 0..samples {
        fence(Ordering::SeqCst);
        let now = black_box(Instant::now());
        fence(Ordering::SeqCst);
        let elapsed = now.checked_duration_since(origin);
        let ns = match elapsed {
            Some(d) => u64::try_from(d.as_nanos()).unwrap_or(u64::MAX),
            None => {
                let prev = timestamps_ns.last().copied().unwrap_or(0);
                return Err(TimerError::ClockInversion {
                    inversions: 1,
                    first_index: i,
                    prev_ns: prev,
                    next_ns: 0,
                });
            }
        };
        timestamps_ns.push(ns);
        // Tiny deterministic dependent work so fast clocks step cleanly without sleeping.
        for _ in 0..32 {
            spin = black_box(spin.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1));
        }
    }
    let _ = black_box(spin);
    verify_timer_samples(TimerClockSource::platform_default(), true, &timestamps_ns)
}

/// Verifies a sequence of nanosecond timestamps for serialization and strict monotonicity.
///
/// Rejects unserialized clocks, sequences shorter than 2 samples, and any backward step
/// (`timestamps_ns[i] < timestamps_ns[i - 1]`).
pub fn verify_timer_samples(
    clock_source: TimerClockSource,
    serialized: bool,
    timestamps_ns: &[u64],
) -> Result<TimerAudit, TimerError> {
    if !serialized {
        return Err(TimerError::UnserializedTimer);
    }
    if timestamps_ns.len() < 2 {
        return Err(TimerError::InsufficientSamples {
            got: timestamps_ns.len(),
            min: 2,
        });
    }

    let mut inversions = 0usize;
    let mut first_inv: Option<(usize, u64, u64)> = None;
    let mut deltas = Vec::with_capacity(timestamps_ns.len() - 1);
    let mut min_positive = u64::MAX;
    let mut max_step = 0u64;

    for i in 1..timestamps_ns.len() {
        let prev = timestamps_ns[i - 1];
        let next = timestamps_ns[i];
        if next < prev {
            inversions += 1;
            if first_inv.is_none() {
                first_inv = Some((i, prev, next));
            }
        } else {
            let delta = next - prev;
            deltas.push(delta);
            if delta > 0 && delta < min_positive {
                min_positive = delta;
            }
            if delta > max_step {
                max_step = delta;
            }
        }
    }

    if let Some((first_index, prev_ns, next_ns)) = first_inv {
        return Err(TimerError::ClockInversion {
            inversions,
            first_index,
            prev_ns,
            next_ns,
        });
    }

    deltas.sort_unstable();
    let median_step_ns = deltas[deltas.len() / 2];
    Ok(TimerAudit {
        clock_source,
        serialized,
        samples: timestamps_ns.len(),
        inversions: 0,
        min_positive_step_ns: if min_positive == u64::MAX {
            0
        } else {
            min_positive
        },
        median_step_ns,
        max_step_ns: max_step,
    })
}

/// Checks whether an unserialized read severely under-measured a serialized reference chain.
///
/// Grounded on `materith/cpu/timing-ooo-harness`, where unserialized `cntvct_el0` reads
/// under-measure a 16-op `fsqrt+fadd` chain by `>6900x` on Super and `93x` on Perf.
pub fn check_serialization_floor(
    serialized_ns: f64,
    unserialized_ns: f64,
    max_ratio: f64,
) -> Result<f64, TimerError> {
    if !serialized_ns.is_finite() || serialized_ns <= 0.0 {
        return Err(TimerError::InvalidNumericInput(
            "serialized_ns must be finite and positive",
        ));
    }
    if !unserialized_ns.is_finite() || unserialized_ns <= 0.0 {
        return Err(TimerError::InvalidNumericInput(
            "unserialized_ns must be finite and positive",
        ));
    }
    if !max_ratio.is_finite() || max_ratio < 1.0 {
        return Err(TimerError::InvalidNumericInput(
            "max_ratio must be finite and >= 1.0",
        ));
    }
    let ratio = serialized_ns / unserialized_ns;
    if ratio > max_ratio {
        return Err(TimerError::UnserializedUnderMeasurement { ratio, max_ratio });
    }
    Ok(ratio)
}

/// Reason attached to a [`LayoutSensitivityVerdict`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutVerdictReason {
    /// Observed timing delta exceeds both measured layout-shift variance and the cluster floor.
    StableDelta,
    /// Observed timing delta falls inside measured multi-shift code-layout variance.
    WithinLayoutVarianceBand,
    /// Observed timing delta falls inside the calibrated cluster alignment noise floor.
    WithinClusterAlignmentFloor,
    /// Baseline and candidate used different optimization levels while staying near the noise band.
    OptLevelMismatch,
}

/// Result of testing a candidate speedup against code-layout alignment sensitivity.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutSensitivityVerdict {
    /// Median of the baseline layout-shift medians.
    pub baseline_median: f64,
    /// Candidate median measurement.
    pub candidate_median: f64,
    /// Absolute percentage delta `|candidate - baseline| / baseline * 100`.
    pub timing_delta_pct: f64,
    /// Measured percentage spread `(max - min) / median * 100` across baseline layout shifts.
    pub layout_variance_pct: f64,
    /// Effective guard floor `max(layout_variance_pct, cluster_floor_pct)`.
    pub layout_noise_floor_pct: f64,
    /// Number of baseline layout shifts evaluated.
    pub shift_count: usize,
    /// Whether the observed delta clears all layout-sensitivity and opt-level guards.
    pub verdict_stable: bool,
    /// Structured reason for acceptance or rejection.
    pub reason: LayoutVerdictReason,
}

/// Evaluates whether a candidate-vs-baseline timing delta is stable against code-layout jitter.
///
/// `baseline_shift_medians` holds one median timing per code-layout perturbation seed (`>= 2`
/// shifts required to measure layout variance). `cluster_floor_pct` supplies a calibrated minimum
/// alignment floor (e.g. [`APPLE_M5_PRO_SUPER_ALIGNMENT_FLOOR_PCT`] or `0.0` when relying solely
/// on empirical shift variance).
pub fn check_layout_sensitivity(
    baseline_shift_medians: &[f64],
    candidate_median: f64,
    cluster_floor_pct: f64,
    baseline_opt: OptLevel,
    candidate_opt: OptLevel,
) -> Result<LayoutSensitivityVerdict, TimerError> {
    if baseline_shift_medians.len() < 2 {
        return Err(TimerError::InsufficientSamples {
            got: baseline_shift_medians.len(),
            min: 2,
        });
    }
    if baseline_shift_medians
        .iter()
        .any(|v| !v.is_finite() || *v <= 0.0)
    {
        return Err(TimerError::InvalidNumericInput(
            "baseline_shift_medians must be finite and positive",
        ));
    }
    if !candidate_median.is_finite() || candidate_median <= 0.0 {
        return Err(TimerError::InvalidNumericInput(
            "candidate_median must be finite and positive",
        ));
    }
    if !cluster_floor_pct.is_finite() || cluster_floor_pct < 0.0 {
        return Err(TimerError::InvalidNumericInput(
            "cluster_floor_pct must be finite and non-negative",
        ));
    }

    let mut sorted = baseline_shift_medians.to_vec();
    sorted.sort_by(f64::total_cmp);
    let min_v = sorted[0];
    let max_v = sorted[sorted.len() - 1];
    let baseline_median = if sorted.len() % 2 == 1 {
        sorted[sorted.len() / 2]
    } else {
        let hi = sorted.len() / 2;
        0.5 * (sorted[hi - 1] + sorted[hi])
    };

    let layout_variance_pct = (max_v - min_v) / baseline_median * 100.0;
    let timing_delta_pct = (candidate_median - baseline_median).abs() / baseline_median * 100.0;
    let layout_noise_floor_pct = layout_variance_pct.max(cluster_floor_pct);

    let (verdict_stable, reason) = if baseline_opt != candidate_opt {
        (false, LayoutVerdictReason::OptLevelMismatch)
    } else if timing_delta_pct <= layout_variance_pct {
        (false, LayoutVerdictReason::WithinLayoutVarianceBand)
    } else if timing_delta_pct <= cluster_floor_pct {
        (false, LayoutVerdictReason::WithinClusterAlignmentFloor)
    } else {
        (true, LayoutVerdictReason::StableDelta)
    };

    Ok(LayoutSensitivityVerdict {
        baseline_median,
        candidate_median,
        timing_delta_pct,
        layout_variance_pct,
        layout_noise_floor_pct,
        shift_count: baseline_shift_medians.len(),
        verdict_stable,
        reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_serialized_timer_probe_is_monotonic_with_zero_inversions() {
        let audit = probe_serialized_timer(32).expect("live serialized timer must pass");
        assert!(audit.serialized);
        assert_eq!(audit.samples, 32);
        assert_eq!(audit.inversions, 0);
        let pairs = audit.to_condition_pairs();
        assert!(pairs
            .iter()
            .any(|(k, v)| *k == "timer_serialized" && v == "true"));
        assert!(pairs
            .iter()
            .any(|(k, v)| *k == "timer_inversions" && v == "0"));
    }

    #[test]
    fn clock_inversion_and_unserialized_reads_fail_closed() {
        let err = verify_timer_samples(
            TimerClockSource::CntvctEl0Isb,
            true,
            &[100, 140, 180, 175, 220],
        )
        .expect_err("backward step must fail closed");
        assert_eq!(
            err,
            TimerError::ClockInversion {
                inversions: 1,
                first_index: 3,
                prev_ns: 180,
                next_ns: 175,
            }
        );

        let unser = verify_timer_samples(TimerClockSource::CntvctEl0Isb, false, &[10, 20, 30])
            .expect_err("unserialized clock must be rejected");
        assert_eq!(unser, TimerError::UnserializedTimer);

        // Materith Super 16-op fsqrt+fadd chain: 69.21 ns serialized vs 0.01 ns unserialized.
        let ratio_err = check_serialization_floor(69.21, 0.01, 1.5)
            .expect_err("unserialized under-measurement must fail closed");
        assert!(matches!(
            ratio_err,
            TimerError::UnserializedUnderMeasurement { ratio, .. } if ratio > 6000.0
        ));
    }

    #[test]
    fn clean_interleaved_fixture_accepts_real_speedup_and_rejects_layout_shift_bias() {
        // Clean fixture: tight 1.5% shift spread, candidate 24% faster, matching -O3.
        let clean = check_layout_sensitivity(
            &[100.0, 100.8, 101.5],
            76.0,
            APPLE_M5_PRO_SUPER_ALIGNMENT_FLOOR_PCT,
            OptLevel::O3,
            OptLevel::O3,
        )
        .expect("clean fixture");
        assert!(clean.verdict_stable);
        assert_eq!(clean.reason, LayoutVerdictReason::StableDelta);

        // Synthetic layout-shift bias control: 15.2% alignment spread across shifts masks a
        // claimed 7.6% speedup (within measured variance band).
        let shifted = check_layout_sensitivity(
            &[100.0, 108.0, 115.2],
            99.8,
            APPLE_M5_PRO_SUPER_ALIGNMENT_FLOOR_PCT,
            OptLevel::O3,
            OptLevel::O3,
        )
        .expect("layout-shift control");
        assert!(!shifted.verdict_stable);
        assert_eq!(
            shifted.reason,
            LayoutVerdictReason::WithinLayoutVarianceBand
        );

        // Small 6.0% delta with tight shifts still rejected when inside the calibrated 10.1%
        // Super-core 64 B loop-entry alignment floor.
        let floor_hit = check_layout_sensitivity(
            &[100.0, 100.5, 101.0],
            94.5,
            APPLE_M5_PRO_SUPER_ALIGNMENT_FLOOR_PCT,
            OptLevel::O2,
            OptLevel::O2,
        )
        .expect("floor control");
        assert!(!floor_hit.verdict_stable);
        assert_eq!(
            floor_hit.reason,
            LayoutVerdictReason::WithinClusterAlignmentFloor
        );

        // Mismatched -O2 vs -O3 rejected explicitly.
        let mismatch = check_layout_sensitivity(
            &[100.0, 100.5, 101.0],
            75.0,
            OPT_LEVEL_DELTA_FLOOR_PCT,
            OptLevel::O2,
            OptLevel::O3,
        )
        .expect("opt mismatch control");
        assert!(!mismatch.verdict_stable);
        assert_eq!(mismatch.reason, LayoutVerdictReason::OptLevelMismatch);
    }

    #[test]
    fn build_layout_metadata_emits_schema_compatible_condition_pairs() {
        let meta = BuildLayoutMetadata {
            compiler: "rustc 1.87.0".to_string(),
            opt_level: OptLevel::O3,
            target: "aarch64-apple-darwin".to_string(),
            layout_seed: 2,
            binary_digest: "deadbeef".to_string(),
        };
        let pairs = meta.to_condition_pairs();
        assert_eq!(pairs.len(), 5);
        assert_eq!(pairs[1], ("build_opt_level", "O3".to_string()));
        assert_eq!(pairs[3], ("layout_seed", "2".to_string()));
    }
}
