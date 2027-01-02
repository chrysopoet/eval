use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::domain::{Conditions, Direction, Observation, RunData, COMPLETED};
use crate::serving::{flag, number};
use crate::workflow::BATCH;

use super::{check_response_sanity, ResponseSample, ResponseSanityPolicy, ServingGateError};

/// Default depth fractions for 3-depth needle retrieval across the target context.
pub const DEFAULT_NEEDLE_DEPTHS: [f64; 3] = [0.10, 0.50, 0.90];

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
            splitmix64_mix(nanos ^ pid.rotate_left(19) ^ salt.wrapping_mul(0x9e37_79b9_7f4a_7c15));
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
        splitmix64_mix(self.state)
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

fn splitmix64_mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}
