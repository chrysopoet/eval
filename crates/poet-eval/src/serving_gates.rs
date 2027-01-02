//! Reusable offline-verified grading and methodology gates for LLM-serving evaluations
//! (ADR `chrysopoet/eval/llm-serving-methodology-guards`, claim `c2`).
//!
//! Pure core module with zero external dependencies:
//! - **Multi-depth needle retrieval:** generates unique random-code haystacks at configurable depths
//!   (default 3 depths: 10%, 50%, 90%) across the full target context and grades exact code recall.
//! - **Repeated-shingle output loop detection:** detects both repeated word n-gram loops and
//!   whitespace-free character loops so degenerate generations cannot pass throughput benchmarks.
//! - **Failed / truncated response rejection:** rejects transport failures, non-2xx statuses, empty
//!   outputs, short completions, and truncated `finish_reason` values (e.g. `"length"`).
//! - **Power-source confounder rejection:** refuses battery/UPS/unknown power states and mid-run
//!   AC-to-battery transitions (with pure offline parsers for macOS `pmset` and Linux `sysfs`).
//! - **Serialized neighboring-control acceptance:** validates `control -> candidate -> control`
//!   triads against control drift caps, primary-metric gain requirements, and per-metric secondary
//!   regression caps (for example `<= 3%`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::domain::{Conditions, Direction, Observation, RunData, Value, COMPLETED};
use crate::workflow::BATCH;

/// Default depth fractions for 3-depth needle retrieval across the target context.
pub const DEFAULT_NEEDLE_DEPTHS: [f64; 3] = [0.10, 0.50, 0.90];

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
            Self::RequestFailed { detail } => write!(f, "LLM request failed sanity gate: {detail}"),
            Self::EmptyResponse => write!(f, "LLM completion was empty"),
            Self::TooFewCompletionTokens { observed, minimum } => write!(
                f,
                "completion produced {observed} token(s), below minimum {minimum}"
            ),
            Self::TruncatedResponse { finish_reason } => {
                write!(f, "LLM response terminated with rejected finish_reason '{finish_reason}'")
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
                write!(f, "power-source gate refused run: no power snapshots provided")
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

// ---------------------------------------------------------------------------
// 1. Multi-depth random-code needle retrieval
// ---------------------------------------------------------------------------

/// Specification for generating a multi-depth long-context needle retrieval suite.
#[derive(Debug, Clone, PartialEq)]
pub struct NeedleSuiteConfig {
    /// Approximate target haystack size in words (scales cleanly to target context lengths).
    pub target_words: usize,
    /// Relative insertion depths in `[0.0, 1.0]` (defaults to `[0.10, 0.50, 0.90]`).
    pub depths: Vec<f64>,
    /// Minimum number of depths that must pass exact code retrieval (defaults to all depths).
    pub min_pass_count: usize,
    /// Whether code matching is case-sensitive (defaults to `true`).
    pub case_sensitive: bool,
}

impl NeedleSuiteConfig {
    /// Creates a 3-depth needle suite configuration (`10%`, `50%`, `90%`) requiring all 3 depths
    /// to pass exact case-sensitive retrieval.
    pub fn three_depth(target_words: usize) -> Self {
        Self {
            target_words,
            depths: DEFAULT_NEEDLE_DEPTHS.to_vec(),
            min_pass_count: DEFAULT_NEEDLE_DEPTHS.len(),
            case_sensitive: true,
        }
    }

    /// Overrides the depth fractions and updates `min_pass_count` to require all depths.
    pub fn with_depths(mut self, depths: Vec<f64>) -> Self {
        self.min_pass_count = depths.len();
        self.depths = depths;
        self
    }

    /// Overrides the minimum number of depths that must pass retrieval.
    pub fn with_min_pass_count(mut self, min_pass_count: usize) -> Self {
        self.min_pass_count = min_pass_count;
        self
    }

    /// Validates that depths and thresholds are well-formed.
    pub fn validate(&self) -> Result<(), ServingGateError> {
        if self.target_words < 24 {
            return Err(ServingGateError::InvalidPolicy(
                "target_words must be at least 24".into(),
            ));
        }
        if self.depths.is_empty() {
            return Err(ServingGateError::InvalidPolicy(
                "at least one needle depth is required".into(),
            ));
        }
        for (idx, &d) in self.depths.iter().enumerate() {
            if !d.is_finite() || !(0.0..=1.0).contains(&d) {
                return Err(ServingGateError::InvalidPolicy(format!(
                    "needle depth at index {idx} must be finite and within [0.0, 1.0], got {d}"
                )));
            }
        }
        if self.min_pass_count == 0 || self.min_pass_count > self.depths.len() {
            return Err(ServingGateError::InvalidPolicy(format!(
                "min_pass_count ({}) must be in 1..={}",
                self.min_pass_count,
                self.depths.len()
            )));
        }
        Ok(())
    }
}

/// One generated long-context needle retrieval prompt at a specific depth.
#[derive(Debug, Clone, PartialEq)]
pub struct NeedlePrompt {
    /// Zero-based index within the suite.
    pub depth_index: usize,
    /// Target fractional insertion depth in `[0.0, 1.0]`.
    pub depth_fraction: f64,
    /// Unique random verification code embedded inside the haystack.
    pub expected_code: String,
    /// Full haystack prompt text containing the embedded needle and retrieval question.
    pub prompt: String,
    /// Actual word count of the generated prompt.
    pub word_count: usize,
}

/// Deterministic or entropy-seeded generator for unique-code multi-depth needle retrieval prompts.
#[derive(Debug, Clone)]
pub struct NeedleSuiteGenerator {
    state: u64,
    issued_codes: BTreeSet<String>,
}

impl NeedleSuiteGenerator {
    /// Creates a deterministic generator for reproducible offline tests.
    pub fn from_seed(seed: u64) -> Self {
        Self {
            state: seed ^ 0x517c_c1b7_2722_0a95,
            issued_codes: BTreeSet::new(),
        }
    }

    /// Creates a generator seeded from system time, PID, and a monotonic counter.
    pub fn from_system_entropy() -> Self {
        static SALT: AtomicU64 = AtomicU64::new(1);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        let pid = u64::from(std::process::id());
        let salt = SALT.fetch_add(1, Ordering::Relaxed);
        let seed =
            splitmix64(nanos ^ pid.rotate_left(19) ^ salt.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        Self::from_seed(seed)
    }

    /// Generates a unique high-entropy verification code (for example `NDL-A3F1-90C2-7E4B`).
    pub fn next_code(&mut self) -> String {
        loop {
            let hi = self.next_u64();
            let lo = self.next_u64();
            let code = format!(
                "NDL-{:04X}-{:04X}-{:04X}",
                (hi >> 48) as u16,
                (hi >> 16) as u16,
                (lo >> 32) as u16,
            );
            if self.issued_codes.insert(code.clone()) {
                return code;
            }
        }
    }

    /// Builds a complete multi-depth needle retrieval suite according to `config`.
    ///
    /// Each prompt uses distinct numbered log entries so neighboring depths do not collapse into
    /// identical filler prefixes and cannot be answered from pretraining memory.
    pub fn generate_suite(
        &mut self,
        config: &NeedleSuiteConfig,
    ) -> Result<Vec<NeedlePrompt>, ServingGateError> {
        config.validate()?;
        let mut prompts = Vec::with_capacity(config.depths.len());
        let suite_salt = self.next_u64() & 0xffff_ffff;
        for (depth_index, &depth_fraction) in config.depths.iter().enumerate() {
            let code = self.next_code();
            let needle_line =
                format!("ARCHIVE VERIFICATION RECORD: the authoritative retrieval code is {code}.");
            let question =
                "Question: Reply with ONLY the exact authoritative retrieval code from the archive.";

            let reserved_words =
                needle_line.split_whitespace().count() + question.split_whitespace().count() + 8;
            let filler_budget = config.target_words.saturating_sub(reserved_words);
            let before_budget = ((filler_budget as f64) * depth_fraction).round() as usize;
            let after_budget = filler_budget.saturating_sub(before_budget);

            let mut out = String::with_capacity(config.target_words * 7);
            out.push_str(&format!(
                "Session archive {:08X} depth-slot {} begins.\n",
                suite_salt, depth_index
            ));
            let mut entry_id: u64 = 1;
            let mut before_words = 0usize;
            while before_words < before_budget {
                let line = self.filler_sentence(suite_salt, depth_index, entry_id);
                before_words += line.split_whitespace().count();
                out.push_str(&line);
                out.push('\n');
                entry_id += 1;
            }

            out.push_str(&needle_line);
            out.push('\n');

            let mut after_words = 0usize;
            while after_words < after_budget {
                let line = self.filler_sentence(suite_salt, depth_index, entry_id);
                after_words += line.split_whitespace().count();
                out.push_str(&line);
                out.push('\n');
                entry_id += 1;
            }

            out.push_str(question);
            let word_count = out.split_whitespace().count();
            prompts.push(NeedlePrompt {
                depth_index,
                depth_fraction,
                expected_code: code,
                prompt: out,
                word_count,
            });
        }
        Ok(prompts)
    }

    fn filler_sentence(&mut self, suite_salt: u64, depth_index: usize, entry_id: u64) -> String {
        const REGIONS: [&str; 8] = [
            "north", "south", "east", "west", "central", "coastal", "alpine", "valley",
        ];
        const SUBSYSTEMS: [&str; 8] = [
            "scheduler",
            "router",
            "cache",
            "ledger",
            "beacon",
            "scanner",
            "relay",
            "meter",
        ];
        const STATUSES: [&str; 6] = [
            "nominal", "steady", "balanced", "verified", "synced", "idle",
        ];
        let r = self.next_u64();
        let region = REGIONS[(r as usize) % REGIONS.len()];
        let subsystem = SUBSYSTEMS[((r >> 8) as usize) % SUBSYSTEMS.len()];
        let status = STATUSES[((r >> 16) as usize) % STATUSES.len()];
        let metric = (r >> 24) % 997;
        format!(
            "Log {suite_salt:08X}-{depth_index}-{entry_id}: {region} {subsystem} reported {status} reading {metric} during routine telemetry sweep."
        )
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        splitmix64(self.state)
    }
}

/// Graded result for one depth in a multi-depth needle retrieval suite.
#[derive(Debug, Clone, PartialEq)]
pub struct NeedleDepthResult {
    /// Zero-based index of this depth.
    pub depth_index: usize,
    /// Target fractional insertion depth in `[0.0, 1.0]`.
    pub depth_fraction: f64,
    /// Expected verification code.
    pub expected_code: String,
    /// Whether the response contained the exact expected code and passed sanity checks.
    pub retrieved: bool,
    /// Optional reason why this depth failed (for example, missed code or truncated output).
    pub failure_reason: Option<String>,
}

/// Aggregate verdict for a multi-depth needle retrieval suite.
#[derive(Debug, Clone, PartialEq)]
pub struct NeedleSuiteVerdict {
    /// Per-depth grading outcomes.
    pub depths: Vec<NeedleDepthResult>,
    /// Number of depths that passed retrieval.
    pub passed: usize,
    /// Total number of depths graded.
    pub total: usize,
    /// Fraction of depths that passed (`passed / total`).
    pub retrieval_rate: f64,
}

impl NeedleSuiteVerdict {
    /// Converts this verdict into `poet-eval` observations for persistence in SQLite batches.
    pub fn to_observations(&self) -> Vec<Observation> {
        vec![
            flag(COMPLETED, true),
            flag("needle_gate_passed", self.passed == self.total),
            number(
                "needle_retrieval_rate",
                self.retrieval_rate,
                "ratio",
                Direction::HigherIsBetter,
            ),
            number(
                "needle_depths_passed",
                self.passed as f64,
                "count",
                Direction::HigherIsBetter,
            ),
            number(
                "needle_depths_total",
                self.total as f64,
                "count",
                Direction::NoPreference,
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

/// Grades one needle prompt against one model response (applying `sanity` checks first when
/// supplied).
pub fn grade_needle_response(
    prompt: &NeedlePrompt,
    response: &ResponseSample,
    case_sensitive: bool,
    sanity: Option<&ResponseSanityPolicy>,
) -> NeedleDepthResult {
    if let Some(policy) = sanity {
        if let Err(err) = check_response_sanity(response, policy) {
            return NeedleDepthResult {
                depth_index: prompt.depth_index,
                depth_fraction: prompt.depth_fraction,
                expected_code: prompt.expected_code.clone(),
                retrieved: false,
                failure_reason: Some(err.to_string()),
            };
        }
    }

    let matched = if case_sensitive {
        contains_isolated_code(&response.completion_text, &prompt.expected_code)
    } else {
        contains_isolated_code(
            &response.completion_text.to_ascii_lowercase(),
            &prompt.expected_code.to_ascii_lowercase(),
        )
    };

    NeedleDepthResult {
        depth_index: prompt.depth_index,
        depth_fraction: prompt.depth_fraction,
        expected_code: prompt.expected_code.clone(),
        retrieved: matched,
        failure_reason: (!matched).then(|| {
            format!(
                "expected code '{}' not found in completion",
                prompt.expected_code
            )
        }),
    }
}

/// Grades all depths of a needle suite and fails closed with
/// [`ServingGateError::NeedleRetrievalFailed`] if fewer than `config.min_pass_count` depths pass.
pub fn grade_needle_suite(
    prompts: &[NeedlePrompt],
    responses: &[ResponseSample],
    config: &NeedleSuiteConfig,
    sanity: Option<&ResponseSanityPolicy>,
) -> Result<NeedleSuiteVerdict, ServingGateError> {
    config.validate()?;
    if prompts.len() != responses.len() || prompts.is_empty() {
        return Err(ServingGateError::InvalidPolicy(format!(
            "needle prompt count ({}) must be non-empty and match response count ({})",
            prompts.len(),
            responses.len()
        )));
    }
    let mut results = Vec::with_capacity(prompts.len());
    let mut passed = 0usize;
    let mut failed_depths = Vec::new();
    for (prompt, response) in prompts.iter().zip(responses.iter()) {
        let res = grade_needle_response(prompt, response, config.case_sensitive, sanity);
        if res.retrieved {
            passed += 1;
        } else {
            failed_depths.push(prompt.depth_index);
        }
        results.push(res);
    }
    let total = results.len();
    let required = config.min_pass_count.min(total);
    if passed < required {
        return Err(ServingGateError::NeedleRetrievalFailed {
            passed,
            total,
            required,
            failed_depths,
        });
    }
    Ok(NeedleSuiteVerdict {
        depths: results,
        passed,
        total,
        retrieval_rate: passed as f64 / total as f64,
    })
}

/// Checks whether `code` appears in `haystack` without being immediately glued to another ASCII
/// alphanumeric character (so `NDL-1234-5678-9ABC0` does not falsely match `NDL-1234-5678-9ABC`).
fn contains_isolated_code(haystack: &str, code: &str) -> bool {
    if code.is_empty() {
        return false;
    }
    let bytes = haystack.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(code) {
        let pos = start + rel;
        let end = pos + code.len();
        let left_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

// ---------------------------------------------------------------------------
// 2. Repeated-shingle output loop detection
// ---------------------------------------------------------------------------

/// Policy configuring repeated-shingle output loop detection.
#[derive(Debug, Clone, PartialEq)]
pub struct ShingleLoopPolicy {
    /// Number of consecutive normalized words per word shingle (default `8`).
    pub shingle_words: usize,
    /// Trip if any word shingle occurs at least this many times (default `3`).
    pub max_occurrences: usize,
    /// Trip if the fraction of repeated word shingles reaches this threshold (default `0.25`).
    pub max_repeated_shingle_ratio: f64,
    /// Minimum word count before `max_repeated_shingle_ratio` is enforced (default `32`).
    pub min_words_for_ratio: usize,
    /// Character window size for whitespace-free repetition detection (default `32`).
    pub char_shingle_len: usize,
    /// Trip if any character window occurs at least this many times in a dense run (default `4`).
    pub max_char_occurrences: usize,
}

impl Default for ShingleLoopPolicy {
    fn default() -> Self {
        Self {
            shingle_words: 8,
            max_occurrences: 3,
            max_repeated_shingle_ratio: 0.25,
            min_words_for_ratio: 32,
            char_shingle_len: 32,
            max_char_occurrences: 4,
        }
    }
}

impl ShingleLoopPolicy {
    /// Validates that shingle lengths and thresholds are well-formed.
    pub fn validate(&self) -> Result<(), ServingGateError> {
        if self.shingle_words < 2 {
            return Err(ServingGateError::InvalidPolicy(
                "shingle_words must be at least 2".into(),
            ));
        }
        if self.max_occurrences < 2 {
            return Err(ServingGateError::InvalidPolicy(
                "max_occurrences must be at least 2".into(),
            ));
        }
        if !self.max_repeated_shingle_ratio.is_finite()
            || !(0.0..=1.0).contains(&self.max_repeated_shingle_ratio)
        {
            return Err(ServingGateError::InvalidPolicy(
                "max_repeated_shingle_ratio must be finite and within [0.0, 1.0]".into(),
            ));
        }
        if self.char_shingle_len < 4 || self.max_char_occurrences < 2 {
            return Err(ServingGateError::InvalidPolicy(
                "char_shingle_len must be >= 4 and max_char_occurrences >= 2".into(),
            ));
        }
        Ok(())
    }
}

/// Diagnostic summary returned by [`analyze_shingle_loop`] and [`detect_shingle_loop`].
#[derive(Debug, Clone, PartialEq)]
pub struct ShingleLoopReport {
    /// Total normalized word count in the analyzed text.
    pub word_count: usize,
    /// Total word shingles extracted.
    pub total_word_shingles: usize,
    /// Maximum number of times any single word shingle appeared.
    pub max_word_shingle_occurrences: usize,
    /// Fraction of word shingles that repeated an earlier shingle (`0.0..=1.0`).
    pub repeated_word_shingle_ratio: f64,
    /// Most frequent word shingle observed, if any.
    pub top_word_shingle: Option<String>,
    /// Maximum occurrences observed for a non-overlapping character window.
    pub max_char_shingle_occurrences: usize,
    /// Most frequent character window observed, if any.
    pub top_char_shingle: Option<String>,
}

/// Computes shingle repetition diagnostics for `text` without failing.
pub fn analyze_shingle_loop(
    text: &str,
    policy: &ShingleLoopPolicy,
) -> Result<ShingleLoopReport, ServingGateError> {
    policy.validate()?;
    let words: Vec<String> = text
        .split_whitespace()
        .map(normalize_word_token)
        .filter(|w| !w.is_empty())
        .collect();
    let word_count = words.len();

    let mut total_word_shingles = 0usize;
    let mut repeated_word_shingles = 0usize;
    let mut max_word_occ = 0usize;
    let mut top_word: Option<String> = None;

    if words.len() >= policy.shingle_words {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for window in words.windows(policy.shingle_words) {
            total_word_shingles += 1;
            let key = window.join(" ");
            let entry = counts.entry(key).or_insert(0);
            *entry += 1;
            if *entry > 1 {
                repeated_word_shingles += 1;
            }
            if *entry > max_word_occ {
                max_word_occ = *entry;
                top_word = Some(window.join(" "));
            }
        }
    }

    let repeated_ratio = if total_word_shingles > 0 {
        repeated_word_shingles as f64 / total_word_shingles as f64
    } else {
        0.0
    };

    // Character-level loop check catches whitespace-free loops (e.g., "aaaa..." or CJK loops).
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut max_char_occ = 0usize;
    let mut top_char: Option<String> = None;
    if chars.len() >= policy.char_shingle_len * policy.max_char_occurrences {
        let stride = (policy.char_shingle_len / 2).max(1);
        let mut char_counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut idx = 0usize;
        while idx + policy.char_shingle_len <= chars.len() {
            let chunk: String = chars[idx..idx + policy.char_shingle_len].iter().collect();
            let entry = char_counts.entry(chunk.clone()).or_insert(0);
            *entry += 1;
            if *entry > max_char_occ {
                max_char_occ = *entry;
                top_char = Some(chunk);
            }
            idx += stride;
        }
    }

    Ok(ShingleLoopReport {
        word_count,
        total_word_shingles,
        max_word_shingle_occurrences: max_word_occ,
        repeated_word_shingle_ratio: repeated_ratio,
        top_word_shingle: top_word,
        max_char_shingle_occurrences: max_char_occ,
        top_char_shingle: top_char,
    })
}

/// Inspects `text` for degenerate output loops and fails closed with
/// [`ServingGateError::ShingleLoopDetected`] when any loop threshold is exceeded.
pub fn detect_shingle_loop(
    text: &str,
    policy: &ShingleLoopPolicy,
) -> Result<ShingleLoopReport, ServingGateError> {
    let report = analyze_shingle_loop(text, policy)?;
    if report.max_word_shingle_occurrences >= policy.max_occurrences {
        return Err(ServingGateError::ShingleLoopDetected {
            kind: "word_shingle_count",
            max_occurrences: report.max_word_shingle_occurrences,
            repeated_ratio: report.repeated_word_shingle_ratio,
            sample: report.top_word_shingle.clone().unwrap_or_default(),
        });
    }
    if report.word_count >= policy.min_words_for_ratio
        && report.total_word_shingles > 0
        && report.repeated_word_shingle_ratio >= policy.max_repeated_shingle_ratio
    {
        return Err(ServingGateError::ShingleLoopDetected {
            kind: "word_shingle_ratio",
            max_occurrences: report.max_word_shingle_occurrences,
            repeated_ratio: report.repeated_word_shingle_ratio,
            sample: report.top_word_shingle.clone().unwrap_or_default(),
        });
    }
    if report.max_char_shingle_occurrences >= policy.max_char_occurrences {
        return Err(ServingGateError::ShingleLoopDetected {
            kind: "char_shingle_count",
            max_occurrences: report.max_char_shingle_occurrences,
            repeated_ratio: report.repeated_word_shingle_ratio,
            sample: report.top_char_shingle.clone().unwrap_or_default(),
        });
    }
    Ok(report)
}

fn normalize_word_token(raw: &str) -> String {
    raw.trim_matches(|c: char| !c.is_alphanumeric())
        .to_ascii_lowercase()
}

// ---------------------------------------------------------------------------
// 3. Failed / truncated request sanity gate
// ---------------------------------------------------------------------------

/// Policy guarding individual LLM responses against transport errors, truncation, empty outputs,
/// and repeated-shingle loops.
#[derive(Debug, Clone, PartialEq)]
pub struct ResponseSanityPolicy {
    /// Reject empty or whitespace-only completions (default `true`).
    pub require_non_empty: bool,
    /// Minimum completion tokens required (default `1`).
    pub min_completion_tokens: u64,
    /// `finish_reason` values treated as invalid/truncated (defaults to `["length", "error", "content_filter"]`).
    pub reject_finish_reasons: Vec<String>,
    /// When `true`, reject responses that omit `finish_reason` altogether (default `false`).
    pub require_finish_reason: bool,
    /// Optional repeated-shingle loop detector applied to `completion_text` (defaults to enabled).
    pub shingle_policy: Option<ShingleLoopPolicy>,
}

impl Default for ResponseSanityPolicy {
    fn default() -> Self {
        Self {
            require_non_empty: true,
            min_completion_tokens: 1,
            reject_finish_reasons: vec![
                "length".to_string(),
                "error".to_string(),
                "content_filter".to_string(),
            ],
            require_finish_reason: false,
            shingle_policy: Some(ShingleLoopPolicy::default()),
        }
    }
}

impl ResponseSanityPolicy {
    /// Creates a policy tailored for fixed-token throughput runs where `"length"` termination is
    /// expected, while still rejecting errors, empty replies, and shingle loops.
    pub fn fixed_length_benchmark() -> Self {
        Self {
            reject_finish_reasons: vec!["error".to_string(), "content_filter".to_string()],
            ..Self::default()
        }
    }

    /// Requires the server to explicitly report a non-rejected `finish_reason` (e.g. `"stop"`).
    pub fn with_require_finish_reason(mut self, require: bool) -> Self {
        self.require_finish_reason = require;
        self
    }

    /// Overrides the shingle loop policy (`None` disables loop detection).
    pub fn with_shingle_policy(mut self, shingle_policy: Option<ShingleLoopPolicy>) -> Self {
        self.shingle_policy = shingle_policy;
        self
    }
}

/// Summary of a single LLM response passed to [`check_response_sanity`] or [`grade_needle_response`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseSample {
    /// HTTP status code returned by the server (200..300 considered healthy).
    pub http_status: u16,
    /// Optional transport-level failure detail (causes immediate rejection).
    pub transport_error: Option<String>,
    /// Final completion text produced by the model.
    pub completion_text: String,
    /// Authoritative completion token count (from server usage or tokenizer).
    pub completion_tokens: u64,
    /// Optional `finish_reason` reported by the server (e.g. `"stop"`, `"length"`).
    pub finish_reason: Option<String>,
}

impl ResponseSample {
    /// Constructs a healthy HTTP 200 response sample.
    pub fn ok(
        completion_text: impl Into<String>,
        completion_tokens: u64,
        finish_reason: Option<String>,
    ) -> Self {
        Self {
            http_status: 200,
            transport_error: None,
            completion_text: completion_text.into(),
            completion_tokens,
            finish_reason,
        }
    }
}

/// Validates a single LLM response against transport, status, completeness, truncation, and
/// shingle-loop sanity checks.
pub fn check_response_sanity(
    sample: &ResponseSample,
    policy: &ResponseSanityPolicy,
) -> Result<Option<ShingleLoopReport>, ServingGateError> {
    if let Some(err) = &sample.transport_error {
        return Err(ServingGateError::RequestFailed {
            detail: err.clone(),
        });
    }
    if !(200..300).contains(&sample.http_status) {
        return Err(ServingGateError::RequestFailed {
            detail: format!("HTTP status {}", sample.http_status),
        });
    }
    if policy.require_non_empty && sample.completion_text.trim().is_empty() {
        return Err(ServingGateError::EmptyResponse);
    }
    if sample.completion_tokens < policy.min_completion_tokens {
        return Err(ServingGateError::TooFewCompletionTokens {
            observed: sample.completion_tokens,
            minimum: policy.min_completion_tokens,
        });
    }
    match &sample.finish_reason {
        Some(reason) => {
            let lowered = reason.trim().to_ascii_lowercase();
            if policy
                .reject_finish_reasons
                .iter()
                .any(|r| r.to_ascii_lowercase() == lowered)
            {
                return Err(ServingGateError::TruncatedResponse {
                    finish_reason: reason.clone(),
                });
            }
        }
        None if policy.require_finish_reason => {
            return Err(ServingGateError::MissingFinishReason);
        }
        None => {}
    }
    if let Some(shingle_policy) = &policy.shingle_policy {
        let report = detect_shingle_loop(&sample.completion_text, shingle_policy)?;
        return Ok(Some(report));
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// 4. Power-source (AC vs battery) and thermal confounder gate
// ---------------------------------------------------------------------------

/// Host power supply state observed before, during, or after an evaluation batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerSource {
    /// Connected to mains AC power.
    Ac,
    /// Running on internal battery power (confounder for local-LLM latency/throughput).
    Battery,
    /// Running on uninterruptible power supply battery backup.
    Ups,
    /// Power state could not be determined.
    Unknown,
}

/// One host power and thermal observation recorded during a measurement window.
#[derive(Debug, Clone, PartialEq)]
pub struct PowerSnapshot {
    /// Observed power source.
    pub source: PowerSource,
    /// Optional battery charge percentage in `0.0..=100.0`.
    pub battery_percent: Option<f64>,
    /// Optional host thermal state label (e.g. `"nominal"`, `"fair"`, `"serious"`, `"critical"`).
    pub thermal_state: Option<String>,
    /// Wall-clock timestamp in epoch milliseconds.
    pub recorded_at_ms: i64,
}

impl PowerSnapshot {
    /// Creates a snapshot with only `source` and `recorded_at_ms`.
    pub fn new(source: PowerSource, recorded_at_ms: i64) -> Self {
        Self {
            source,
            battery_percent: None,
            thermal_state: None,
            recorded_at_ms,
        }
    }

    /// Attaches an optional thermal state label.
    pub fn with_thermal_state(mut self, state: impl Into<String>) -> Self {
        self.thermal_state = Some(state.into());
        self
    }
}

/// Policy enforcing AC power stability and thermal hygiene across a measurement batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerPolicy {
    /// Reject battery and UPS snapshots (default `true`).
    pub require_ac: bool,
    /// Allow `PowerSource::Unknown` snapshots (default `false` — fail-closed).
    pub allow_unknown: bool,
    /// Reject any power-source transition across the snapshot sequence (default `true`).
    pub reject_transitions: bool,
    /// Thermal states treated as confounders (defaults to `["serious", "critical"]`).
    pub reject_thermal_states: Vec<String>,
}

impl Default for PowerPolicy {
    fn default() -> Self {
        Self {
            require_ac: true,
            allow_unknown: false,
            reject_transitions: true,
            reject_thermal_states: vec!["serious".to_string(), "critical".to_string()],
        }
    }
}

/// Validated summary of a power-snapshot sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerCheckVerdict {
    /// Number of snapshots verified.
    pub snapshot_count: usize,
    /// Consistent power source observed across the sequence.
    pub source: PowerSource,
    /// Whether every snapshot reported AC power.
    pub on_ac: bool,
}

impl PowerCheckVerdict {
    /// Emits `poet-eval` observations for power-gate auditing.
    pub fn to_observations(&self) -> Vec<Observation> {
        vec![
            flag(COMPLETED, true),
            flag("power_on_ac", self.on_ac),
            number(
                "power_snapshots_verified",
                self.snapshot_count as f64,
                "count",
                Direction::NoPreference,
            ),
        ]
    }
}

/// Validates a sequence of [`PowerSnapshot`]s (for example before and after an evaluation batch).
pub fn check_power_snapshots(
    snapshots: &[PowerSnapshot],
    policy: &PowerPolicy,
) -> Result<PowerCheckVerdict, ServingGateError> {
    if snapshots.is_empty() {
        return Err(ServingGateError::MissingPowerTelemetry);
    }

    let first_source = snapshots[0].source;
    for (index, snap) in snapshots.iter().enumerate() {
        if policy.reject_transitions && index > 0 && snap.source != snapshots[index - 1].source {
            return Err(ServingGateError::PowerSourceTransition {
                from: snapshots[index - 1].source,
                to: snap.source,
                at_index: index,
            });
        }
        match snap.source {
            PowerSource::Ac => {}
            PowerSource::Battery | PowerSource::Ups => {
                if policy.require_ac {
                    return Err(ServingGateError::BatteryConfounder {
                        index,
                        source: snap.source,
                    });
                }
            }
            PowerSource::Unknown => {
                if !policy.allow_unknown {
                    return Err(ServingGateError::UnknownPowerSource { index });
                }
            }
        }
        if let Some(state) = &snap.thermal_state {
            let lowered = state.trim().to_ascii_lowercase();
            if policy
                .reject_thermal_states
                .iter()
                .any(|s| s.to_ascii_lowercase() == lowered)
            {
                return Err(ServingGateError::ThermalConfounder {
                    index,
                    state: state.clone(),
                });
            }
        }
    }

    Ok(PowerCheckVerdict {
        snapshot_count: snapshots.len(),
        source: first_source,
        on_ac: snapshots.iter().all(|s| s.source == PowerSource::Ac),
    })
}

/// Pure parser for macOS `pmset -g batt` stdout into [`PowerSource`].
pub fn parse_pmset_batt_output(stdout: &str) -> PowerSource {
    let lower = stdout.to_ascii_lowercase();
    if lower.contains("'ac power'") || lower.contains("drawing from 'ac power'") {
        PowerSource::Ac
    } else if lower.contains("'battery power'") || lower.contains("drawing from 'battery power'") {
        PowerSource::Battery
    } else if lower.contains("'ups power'") {
        PowerSource::Ups
    } else {
        PowerSource::Unknown
    }
}

/// Pure parser for Linux `/sys/class/power_supply/*/online` contents (`"1"` -> AC, `"0"` -> Battery).
pub fn parse_linux_power_supply_online(contents: &str) -> PowerSource {
    match contents.trim() {
        "1" => PowerSource::Ac,
        "0" => PowerSource::Battery,
        _ => PowerSource::Unknown,
    }
}

// ---------------------------------------------------------------------------
// 5. Serialized neighboring-control (control -> candidate -> control) gate
// ---------------------------------------------------------------------------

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

fn splitmix64(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn flag(name: &str, value: bool) -> Observation {
    Observation {
        name: name.to_string(),
        value: Value::Flag(value),
    }
}

fn number(name: &str, value: f64, unit: &str, better: Direction) -> Observation {
    Observation {
        name: name.to_string(),
        value: Value::Number {
            value,
            unit: unit.to_string(),
            better,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_depth_needle_suite_passes_exact_codes_and_rejects_misses_or_truncation() {
        let mut gen = NeedleSuiteGenerator::from_seed(42);
        let cfg = NeedleSuiteConfig::three_depth(120);
        let prompts = gen.generate_suite(&cfg).expect("generate 3-depth suite");
        assert_eq!(prompts.len(), 3);

        // Verify codes are distinct and placed at increasing positions across the haystack.
        let codes: BTreeSet<&str> = prompts.iter().map(|p| p.expected_code.as_str()).collect();
        assert_eq!(codes.len(), 3);
        let positions: Vec<f64> = prompts
            .iter()
            .map(|p| {
                let pos = p
                    .prompt
                    .find(&p.expected_code)
                    .expect("needle code embedded in prompt");
                pos as f64 / p.prompt.len() as f64
            })
            .collect();
        assert!(positions[0] < positions[1] && positions[1] < positions[2]);

        // Positive control: all 3 depths returned verbatim.
        let good_responses: Vec<ResponseSample> = prompts
            .iter()
            .map(|p| {
                ResponseSample::ok(
                    format!("The code is {}.", p.expected_code),
                    8,
                    Some("stop".into()),
                )
            })
            .collect();
        let sanity = ResponseSanityPolicy::default().with_require_finish_reason(true);
        let verdict = grade_needle_suite(&prompts, &good_responses, &cfg, Some(&sanity))
            .expect("3/3 exact needle retrieval must pass");
        assert_eq!(verdict.passed, 3);
        assert_eq!(verdict.total, 3);
        assert!((verdict.retrieval_rate - 1.0).abs() < 1e-9);
        let run = verdict.to_run_data(
            "needle-3depth",
            Some("cand".into()),
            "b1",
            1_700_000_000_000,
            Conditions::new(),
        );
        run.validate().expect("needle verdict run validates");

        // Negative control 1: middle depth misses the code (hallucinates a near-miss suffix).
        let mut missed = good_responses.clone();
        missed[1].completion_text = format!("{}X", prompts[1].expected_code);
        let err = grade_needle_suite(&prompts, &missed, &cfg, Some(&sanity))
            .expect_err("middle-depth needle miss must fail gate");
        assert_eq!(
            err,
            ServingGateError::NeedleRetrievalFailed {
                passed: 2,
                total: 3,
                required: 3,
                failed_depths: vec![1],
            }
        );

        // Negative control 2: late depth was truncated with finish_reason="length".
        let mut truncated = good_responses;
        truncated[2].finish_reason = Some("length".into());
        let err = grade_needle_suite(&prompts, &truncated, &cfg, Some(&sanity))
            .expect_err("truncated response must fail needle gate");
        assert_eq!(
            err,
            ServingGateError::NeedleRetrievalFailed {
                passed: 2,
                total: 3,
                required: 3,
                failed_depths: vec![2],
            }
        );
    }

    #[test]
    fn shingle_loop_detector_passes_normal_prose_and_catches_word_and_char_loops() {
        let policy = ShingleLoopPolicy::default();

        // Positive control: varied technical explanation passes cleanly.
        let clean = "Local inference latency depends on memory bandwidth during token decode and compute throughput during prompt prefill. \
                     Measuring cold prefill requires injecting a unique prefix before timing starts so KV caches cannot silently reuse prior work. \
                     Concurrent evaluations must verify that all active slots overlap in time instead of serializing behind a single queue.";
        let report = detect_shingle_loop(clean, &policy).expect("varied prose passes");
        assert!(report.max_word_shingle_occurrences <= 1);
        assert_eq!(report.repeated_word_shingle_ratio, 0.0);

        // Negative control 1: verbatim 9-word loop repeated 4 times.
        let phrase = "the model failed to emit stop and kept repeating ";
        let looped = phrase.repeat(4);
        let err = detect_shingle_loop(&looped, &policy).expect_err("word shingle loop must fail");
        assert!(matches!(
            err,
            ServingGateError::ShingleLoopDetected {
                kind: "word_shingle_count",
                max_occurrences: 4,
                ..
            }
        ));

        // Negative control 2: whitespace-free character loop (e.g. token degeneration without spaces).
        let char_loop = "0123456789abcdef0123456789abcdef".repeat(6);
        let err =
            detect_shingle_loop(&char_loop, &policy).expect_err("char shingle loop must fail");
        assert!(matches!(
            err,
            ServingGateError::ShingleLoopDetected {
                kind: "char_shingle_count",
                ..
            }
        ));
    }

    #[test]
    fn response_sanity_rejects_failures_empty_short_and_truncated_outputs() {
        let policy = ResponseSanityPolicy {
            min_completion_tokens: 4,
            require_finish_reason: true,
            ..ResponseSanityPolicy::default()
        };

        let mut transport_err = ResponseSample::ok("valid output text", 8, Some("stop".into()));
        transport_err.transport_error = Some("connection reset".into());
        assert!(matches!(
            check_response_sanity(&transport_err, &policy),
            Err(ServingGateError::RequestFailed { .. })
        ));

        let mut bad_http = ResponseSample::ok("valid output text", 8, Some("stop".into()));
        bad_http.http_status = 503;
        assert!(matches!(
            check_response_sanity(&bad_http, &policy),
            Err(ServingGateError::RequestFailed { .. })
        ));

        let empty = ResponseSample::ok("   \n\t ", 8, Some("stop".into()));
        assert_eq!(
            check_response_sanity(&empty, &policy),
            Err(ServingGateError::EmptyResponse)
        );

        let too_short = ResponseSample::ok("ok", 2, Some("stop".into()));
        assert_eq!(
            check_response_sanity(&too_short, &policy),
            Err(ServingGateError::TooFewCompletionTokens {
                observed: 2,
                minimum: 4
            })
        );

        let truncated = ResponseSample::ok("partial answer...", 64, Some("length".into()));
        assert_eq!(
            check_response_sanity(&truncated, &policy),
            Err(ServingGateError::TruncatedResponse {
                finish_reason: "length".into()
            })
        );

        // Fixed-length benchmark policy explicitly allows finish_reason="length".
        assert!(
            check_response_sanity(&truncated, &ResponseSanityPolicy::fixed_length_benchmark())
                .is_ok()
        );
    }

    #[test]
    fn power_gate_accepts_steady_ac_and_rejects_battery_transitions_unknown_and_thermal() {
        let policy = PowerPolicy::default();

        // Parsers for macOS pmset and Linux sysfs.
        assert_eq!(
            parse_pmset_batt_output(
                "Now drawing from 'AC Power'\n -InternalBattery-0 100%; charged;"
            ),
            PowerSource::Ac
        );
        assert_eq!(
            parse_pmset_batt_output(
                "Now drawing from 'Battery Power'\n -InternalBattery-0 74%; discharging;"
            ),
            PowerSource::Battery
        );
        assert_eq!(parse_linux_power_supply_online("1\n"), PowerSource::Ac);
        assert_eq!(parse_linux_power_supply_online("0\n"), PowerSource::Battery);
        assert_eq!(parse_linux_power_supply_online(""), PowerSource::Unknown);

        // Positive control: steady AC before and after batch.
        let steady_ac = vec![
            PowerSnapshot::new(PowerSource::Ac, 1000).with_thermal_state("nominal"),
            PowerSnapshot::new(PowerSource::Ac, 2000).with_thermal_state("fair"),
        ];
        let verdict = check_power_snapshots(&steady_ac, &policy).expect("steady AC passes");
        assert!(verdict.on_ac);
        assert_eq!(verdict.snapshot_count, 2);

        // Negative control 1: battery power rejected.
        let battery = vec![PowerSnapshot::new(PowerSource::Battery, 1000)];
        assert_eq!(
            check_power_snapshots(&battery, &policy),
            Err(ServingGateError::BatteryConfounder {
                index: 0,
                source: PowerSource::Battery
            })
        );

        // Negative control 2: AC -> Battery transition mid-batch rejected.
        let unplug = vec![
            PowerSnapshot::new(PowerSource::Ac, 1000),
            PowerSnapshot::new(PowerSource::Battery, 2000),
        ];
        assert_eq!(
            check_power_snapshots(&unplug, &policy),
            Err(ServingGateError::PowerSourceTransition {
                from: PowerSource::Ac,
                to: PowerSource::Battery,
                at_index: 1
            })
        );

        // Negative control 3: unknown power refused fail-closed.
        let unknown = vec![PowerSnapshot::new(PowerSource::Unknown, 1000)];
        assert_eq!(
            check_power_snapshots(&unknown, &policy),
            Err(ServingGateError::UnknownPowerSource { index: 0 })
        );

        // Negative control 4: thermal throttling refused even on AC.
        let hot = vec![PowerSnapshot::new(PowerSource::Ac, 1000).with_thermal_state("serious")];
        assert_eq!(
            check_power_snapshots(&hot, &policy),
            Err(ServingGateError::ThermalConfounder {
                index: 0,
                state: "serious".into()
            })
        );
    }

    #[test]
    fn neighbor_triad_accepts_clean_gain_and_rejects_drift_secondary_regression_and_overlap() {
        let policy = NeighborTriadPolicy::new("decode_tok_s", Direction::HigherIsBetter, 2.0)
            .with_max_control_drift_pct(3.0)
            .with_secondary_cap(SecondaryMetricCap::new(
                "cold_prefill_tok_s",
                Direction::HigherIsBetter,
                3.0,
            ))
            .with_secondary_cap(SecondaryMetricCap::new(
                "ttft_ms",
                Direction::LowerIsBetter,
                3.0,
            ));

        let good_triad = NeighborTriad {
            control_before: TriadSnapshot::new("control_before", 1000, 2000)
                .with_metric("decode_tok_s", 50.0)
                .with_metric("cold_prefill_tok_s", 1000.0)
                .with_metric("ttft_ms", 200.0),
            candidate: TriadSnapshot::new("candidate", 2000, 3000)
                .with_metric("decode_tok_s", 56.0) // +11.44% over 50.25 midpoint
                .with_metric("cold_prefill_tok_s", 985.0) // -1.5% regression (within 3% cap)
                .with_metric("ttft_ms", 204.0), // +2.0% higher latency (within 3% cap)
            control_after: TriadSnapshot::new("control_after", 3000, 4000)
                .with_metric("decode_tok_s", 50.5) // 1.0% drift
                .with_metric("cold_prefill_tok_s", 1000.0)
                .with_metric("ttft_ms", 200.0),
        };

        let verdict =
            evaluate_neighbor_triad(&good_triad, &policy).expect("clean triad must be accepted");
        assert!(verdict.primary.improvement_pct > 11.0);
        assert!(verdict.max_observed_drift_pct <= 1.0 + 1e-9);
        assert!(verdict.max_secondary_regression_pct <= 2.0 + 1e-9);
        let run = verdict.to_run_data(
            "triad-check",
            Some("cand".into()),
            "b1",
            4000,
            Conditions::new(),
        );
        run.validate().expect("triad run validates cleanly");

        // Negative control 1: neighboring controls drifted 6% (> 3% cap) due to thermal/host shift.
        let mut drifted = good_triad.clone();
        drifted
            .control_after
            .metrics
            .insert("decode_tok_s".into(), 47.0);
        assert!(matches!(
            evaluate_neighbor_triad(&drifted, &policy),
            Err(ServingGateError::ControlDriftExceeded { ref metric, .. }) if metric == "decode_tok_s"
        ));

        // Negative control 2: secondary metric (cold_prefill_tok_s) regressed 5% (> 3% cap).
        let mut sec_regressed = good_triad.clone();
        sec_regressed
            .candidate
            .metrics
            .insert("cold_prefill_tok_s".into(), 950.0);
        assert!(matches!(
            evaluate_neighbor_triad(&sec_regressed, &policy),
            Err(ServingGateError::SecondaryMetricRegression { ref metric, .. }) if metric == "cold_prefill_tok_s"
        ));

        // Negative control 3: lower-is-better secondary metric (ttft_ms) regressed +5% (> 3% cap).
        let mut ttft_regressed = good_triad.clone();
        ttft_regressed
            .candidate
            .metrics
            .insert("ttft_ms".into(), 210.0);
        assert!(matches!(
            evaluate_neighbor_triad(&ttft_regressed, &policy),
            Err(ServingGateError::SecondaryMetricRegression { ref metric, .. }) if metric == "ttft_ms"
        ));

        // Negative control 4: overlapping timestamps break serialization guarantee.
        let mut overlapping = good_triad;
        overlapping.candidate.started_at_ms = 1500;
        assert!(matches!(
            evaluate_neighbor_triad(&overlapping, &policy),
            Err(ServingGateError::NonSerializedTriad { .. })
        ));
    }
}
