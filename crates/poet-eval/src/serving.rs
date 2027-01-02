//! LLM-serving measurement methodology guards (ADR `chrysopoet/eval/llm-serving-methodology-guards`).
//!
//! Pure, dependency-free domain rules that block three common serving-benchmark traps:
//!
//! 1. **Token accounting (`TokenSource`, `StreamSample`, `evaluate_stream`):** counts tokens
//!    strictly from server usage statistics or a real tokenizer — never from SSE chunk counts,
//!    which under-report multi-token speculative/MTP decoding chunks.
//! 2. **Cold-vs-warm prefill separation (`PrefillMode`, `ColdPrefixGenerator`, `PrefillPolicy`):**
//!    generates unique per-request prefixes before timing starts and rejects any server-reported
//!    prefix-cache hit on a cold-prefill measurement.
//! 3. **Concurrent `cN` throughput and overlap (`ConcurrencyPolicy`, `verify_concurrent`):**
//!    computes aggregate concurrent throughput as `total_completion_tokens / (last_finish - first_start)`
//!    and uses an exact sweep-line check to reject serial or insufficiently overlapping streams.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::domain::{Conditions, Direction, Observation, RunData, Value, COMPLETED};
use crate::summary::spread;
use crate::workflow::BATCH;

/// Why an LLM-serving sample or concurrent batch failed methodology validation.
#[derive(Debug, Clone, PartialEq)]
pub enum ServingError {
    /// Neither server usage statistics nor a real tokenizer count was provided. SSE chunk counts
    /// are never accepted as a substitute because speculative/MTP decoding emits multi-token chunks.
    MissingTokenCount {
        /// How many SSE chunks were observed without a valid token count.
        sse_chunks: u64,
    },
    /// A timing value was non-finite, negative, zero where strictly positive was required, or
    /// out of order (for example, `total_ms < ttft_ms`).
    InvalidTiming {
        /// Human-readable description of the timing invariant violated.
        detail: String,
    },
    /// A token count violated a domain invariant (for example, `cached_tokens > prompt_tokens`).
    InvalidTokenCount {
        /// Human-readable description of the token invariant violated.
        detail: String,
    },
    /// A cold-prefill measurement attempted to reuse a prefix already seen in the series.
    DuplicateColdPrefix {
        /// The reused prefix string.
        prefix: String,
    },
    /// A cold-prefill sample reported server-side prefix-cache hits above the allowed ceiling.
    PrefixCacheHitInColdPrefill {
        /// Cached prompt tokens reported by the server.
        cached_tokens: u64,
        /// Total prompt tokens reported for the request.
        prompt_tokens: u64,
        /// Maximum cached tokens tolerated by policy (0 by default).
        max_allowed: u64,
    },
    /// A warm-prefill sample did not report the required prefix-cache hit.
    MissingWarmCacheHit {
        /// Total prompt tokens reported for the request.
        prompt_tokens: u64,
    },
    /// A warm-prefill request omitted the required shared prefix anchor.
    MissingWarmPrefix {
        /// Expected shared prefix anchor.
        expected: String,
    },
    /// The number of streams observed did not match the expected concurrency `cN`.
    ConcurrencySlotCountMismatch {
        /// Expected concurrent slots (`N`).
        expected: usize,
        /// Observed stream count.
        observed: usize,
    },
    /// Streams did not overlap simultaneously across all `N` slots or fell below the minimum
    /// full-concurrency overlap ratio (either at the request level or during active token decode
    /// when a server silently serializes requests behind a single slot).
    InsufficientConcurrencyOverlap {
        /// Expected concurrent slots (`N`).
        expected_concurrency: usize,
        /// Peak number of streams simultaneously in-flight across `[start_ns, finish_ns]`.
        peak_concurrent: usize,
        /// Peak number of streams simultaneously generating tokens across `[first_token_ns, finish_ns]`.
        peak_concurrent_decode: usize,
        /// Fraction of `[first_start, last_finish]` with all `N` streams active simultaneously.
        full_overlap_ratio: f64,
        /// Required minimum fraction of `[first_start, last_finish]` at full concurrency.
        min_overlap_ratio: f64,
    },
    /// A policy configuration parameter was outside its valid domain.
    InvalidPolicy {
        /// Human-readable description of the invalid policy field.
        detail: String,
    },
}

impl fmt::Display for ServingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTokenCount { sse_chunks } => write!(
                f,
                "missing server usage statistics or real tokenizer count (refusing to substitute {sse_chunks} SSE chunks)"
            ),
            Self::InvalidTiming { detail } => write!(f, "invalid serving timing: {detail}"),
            Self::InvalidTokenCount { detail } => write!(f, "invalid token count: {detail}"),
            Self::DuplicateColdPrefix { prefix } => {
                write!(f, "duplicate cold-prefill prefix reused: '{prefix}'")
            }
            Self::PrefixCacheHitInColdPrefill {
                cached_tokens,
                prompt_tokens,
                max_allowed,
            } => write!(
                f,
                "prefix-cache hit reported during cold prefill ({cached_tokens}/{prompt_tokens} cached tokens exceeds limit {max_allowed})"
            ),
            Self::MissingWarmCacheHit { prompt_tokens } => write!(
                f,
                "warm-prefill policy required a prefix-cache hit, but server reported 0/{prompt_tokens} cached tokens"
            ),
            Self::MissingWarmPrefix { expected } => {
                write!(f, "warm-prefill prompt does not contain shared prefix '{expected}'")
            }
            Self::ConcurrencySlotCountMismatch { expected, observed } => write!(
                f,
                "concurrent c{expected} run expected {expected} streams, observed {observed}"
            ),
            Self::InsufficientConcurrencyOverlap {
                expected_concurrency,
                peak_concurrent,
                peak_concurrent_decode,
                full_overlap_ratio,
                min_overlap_ratio,
            } => write!(
                f,
                "insufficient c{expected_concurrency} overlap: peak concurrent requests = {peak_concurrent}, peak concurrent decode = {peak_concurrent_decode}, full-concurrency overlap ratio = {full_overlap_ratio:.3} (minimum required {min_overlap_ratio:.3})"
            ),
            Self::InvalidPolicy { detail } => write!(f, "invalid serving policy: {detail}"),
        }
    }
}

impl std::error::Error for ServingError {}

/// Whether a measurement targets cold prefill (zero prefix-cache reuse) or warm prefix-cache hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefillMode {
    /// Every request uses a unique random prefix generated before timing starts and forbids
    /// prefix-cache hits.
    Cold,
    /// Requests intentionally share a warm prefix anchor to measure cached-prefix prefill.
    Warm,
}

impl PrefillMode {
    /// Short condition value (`"cold"` or `"warm"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cold => "cold",
            Self::Warm => "warm",
        }
    }
}

/// Server-reported token usage counts from a completion or chat-completion response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsageStats {
    /// Prompt tokens processed by the server (including cached tokens if reported).
    pub prompt_tokens: u64,
    /// Completion tokens generated by the server (total real tokens, never SSE chunk counts).
    pub completion_tokens: u64,
    /// Prompt tokens served from a server prefix cache, when reported (`cached_tokens` / `cache_n`).
    pub cached_tokens: Option<u64>,
    /// Reasoning/thinking tokens included in completion output, when reported.
    pub reasoning_tokens: Option<u64>,
}

/// Provenance-checked token counts for an LLM request.
///
/// Only authoritative server usage statistics or a real tokenizer count are representable;
/// SSE chunk counts are intentionally excluded from this type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenSource {
    /// Counts reported directly by the inference server (`usage` or `timings`).
    ServerUsage(UsageStats),
    /// Counts produced by running a real model tokenizer over prompt and completion text.
    Tokenizer {
        /// Tokenized prompt length.
        prompt_tokens: u64,
        /// Tokenized completion length.
        completion_tokens: u64,
        /// Optional server-reported cached token count paired with tokenizer accounting.
        cached_tokens: Option<u64>,
    },
}

impl TokenSource {
    /// Total prompt tokens.
    pub fn prompt_tokens(self) -> u64 {
        match self {
            Self::ServerUsage(u) => u.prompt_tokens,
            Self::Tokenizer { prompt_tokens, .. } => prompt_tokens,
        }
    }

    /// Total completion tokens.
    pub fn completion_tokens(self) -> u64 {
        match self {
            Self::ServerUsage(u) => u.completion_tokens,
            Self::Tokenizer {
                completion_tokens, ..
            } => completion_tokens,
        }
    }

    /// Server-reported cached prompt tokens, if known.
    pub fn cached_tokens(self) -> Option<u64> {
        match self {
            Self::ServerUsage(u) => u.cached_tokens,
            Self::Tokenizer { cached_tokens, .. } => cached_tokens,
        }
    }

    /// Server-reported reasoning tokens, if known.
    pub fn reasoning_tokens(self) -> Option<u64> {
        match self {
            Self::ServerUsage(u) => u.reasoning_tokens,
            Self::Tokenizer { .. } => None,
        }
    }

    /// Short condition label (`"server_usage"` or `"tokenizer"`).
    pub fn label(self) -> &'static str {
        match self {
            Self::ServerUsage(_) => "server_usage",
            Self::Tokenizer { .. } => "tokenizer",
        }
    }
}

/// Measured client-side stream timings in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StreamTiming {
    /// Time from sending the request to the first non-empty token delta (or full response for
    /// non-streaming endpoints), in milliseconds.
    pub ttft_ms: f64,
    /// Time from sending the request until completion (`[DONE]` or EOF), in milliseconds.
    pub total_ms: f64,
}

/// Validation policy controlling cold-vs-warm prefill enforcement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrefillPolicy {
    /// Expected prefill regime (`Cold` or `Warm`).
    pub mode: PrefillMode,
    /// Maximum cached prompt tokens permitted in `Cold` mode (default: `0`).
    pub max_cold_cached_tokens: u64,
    /// Whether `Warm` mode must observe `cached_tokens > 0` (default: `false`).
    pub require_warm_cache_hit: bool,
}

impl PrefillPolicy {
    /// Strict cold-prefill policy: rejects any request reporting `cached_tokens > 0`.
    pub const fn cold() -> Self {
        Self {
            mode: PrefillMode::Cold,
            max_cold_cached_tokens: 0,
            require_warm_cache_hit: false,
        }
    }

    /// Warm-prefill policy recording cache hit ratios without rejecting cached tokens.
    pub const fn warm(require_cache_hit: bool) -> Self {
        Self {
            mode: PrefillMode::Warm,
            max_cold_cached_tokens: 0,
            require_warm_cache_hit: require_cache_hit,
        }
    }
}

/// Unvalidated single-request sample passed to [`evaluate_stream`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StreamSample {
    /// Client-measured request timings.
    pub timing: StreamTiming,
    /// Authoritative token counts; `None` fails closed with [`ServingError::MissingTokenCount`].
    pub token_source: Option<TokenSource>,
    /// Observed SSE `data:` chunks with deltas (diagnostic only; never used as token count).
    pub sse_chunks: Option<u64>,
    /// Whether this request was prepared as cold or warm prefill.
    pub prefill_mode: PrefillMode,
}

/// Validated metrics computed from a single LLM request.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamMetrics {
    /// Prefill regime (`Cold` or `Warm`).
    pub prefill_mode: PrefillMode,
    /// Token count provenance (`"server_usage"` or `"tokenizer"`).
    pub token_source: &'static str,
    /// Total prompt tokens.
    pub prompt_tokens: u64,
    /// Total completion tokens.
    pub completion_tokens: u64,
    /// Cached prompt tokens, if reported by the server.
    pub cached_tokens: Option<u64>,
    /// Reasoning tokens, if reported by the server.
    pub reasoning_tokens: Option<u64>,
    /// Observed SSE chunks, if streaming.
    pub sse_chunks: Option<u64>,
    /// Ratio `completion_tokens / sse_chunks` (greater than 1.0 under MTP/speculative decoding).
    pub tokens_per_sse_chunk: Option<f64>,
    /// Time to first token, in milliseconds.
    pub ttft_ms: f64,
    /// Total end-to-end request time, in milliseconds.
    pub total_ms: f64,
    /// Inter-token decode span (`total_ms - ttft_ms`), in milliseconds.
    pub decode_ms: f64,
    /// Prompt throughput (`prompt_tokens / (ttft_ms / 1000)`), in tok/s.
    pub prefill_tok_s: f64,
    /// Streaming decode throughput (`(completion_tokens - 1) / (decode_ms / 1000)`), when
    /// `completion_tokens > 1` and `decode_ms > 0`.
    pub decode_tok_s: Option<f64>,
    /// End-to-end generation rate (`completion_tokens / (total_ms / 1000)`), in tok/s.
    pub e2e_tok_s: f64,
    /// Fraction of prompt tokens served from prefix cache (`cached_tokens / prompt_tokens`).
    pub prefix_cache_hit_ratio: Option<f64>,
}

/// Validates a single LLM request sample against `policy` and computes throughput metrics.
pub fn evaluate_stream(
    sample: &StreamSample,
    policy: &PrefillPolicy,
) -> Result<StreamMetrics, ServingError> {
    if sample.prefill_mode != policy.mode {
        return Err(ServingError::InvalidPolicy {
            detail: format!(
                "sample prefill mode '{}' does not match policy '{}'",
                sample.prefill_mode.as_str(),
                policy.mode.as_str()
            ),
        });
    }
    let source = sample.token_source.ok_or(ServingError::MissingTokenCount {
        sse_chunks: sample.sse_chunks.unwrap_or(0),
    })?;
    let prompt_tokens = source.prompt_tokens();
    let completion_tokens = source.completion_tokens();
    let cached_tokens = source.cached_tokens();
    let reasoning_tokens = source.reasoning_tokens();

    validate_tokens(prompt_tokens, completion_tokens, cached_tokens, policy)?;
    validate_timing(sample.timing)?;

    let decode_ms = sample.timing.total_ms - sample.timing.ttft_ms;
    let prefill_tok_s = prompt_tokens as f64 / (sample.timing.ttft_ms / 1000.0);
    let decode_tok_s = if completion_tokens > 1 && decode_ms > 0.0 {
        Some((completion_tokens - 1) as f64 / (decode_ms / 1000.0))
    } else {
        None
    };
    let e2e_tok_s = completion_tokens as f64 / (sample.timing.total_ms / 1000.0);
    let tokens_per_sse_chunk = sample
        .sse_chunks
        .filter(|&chunks| chunks > 0)
        .map(|chunks| completion_tokens as f64 / chunks as f64);
    let prefix_cache_hit_ratio = cached_tokens.map(|cached| cached as f64 / prompt_tokens as f64);

    Ok(StreamMetrics {
        prefill_mode: sample.prefill_mode,
        token_source: source.label(),
        prompt_tokens,
        completion_tokens,
        cached_tokens,
        reasoning_tokens,
        sse_chunks: sample.sse_chunks,
        tokens_per_sse_chunk,
        ttft_ms: sample.timing.ttft_ms,
        total_ms: sample.timing.total_ms,
        decode_ms,
        prefill_tok_s,
        decode_tok_s,
        e2e_tok_s,
        prefix_cache_hit_ratio,
    })
}

impl StreamMetrics {
    /// Converts these metrics into canonical `poet-eval` observations.
    ///
    /// Cold and warm prefill emit distinct observation names (`cold_prefill_tok_s` vs
    /// `warm_prefill_tok_s`) in addition to `prefill_tok_s` so cold and warm prefill series
    /// cannot be conflated in downstream summaries or comparisons.
    pub fn to_observations(&self) -> Vec<Observation> {
        let mut obs = vec![
            flag(COMPLETED, true),
            number(
                "prompt_tokens",
                self.prompt_tokens as f64,
                "tokens",
                Direction::NoPreference,
            ),
            number(
                "completion_tokens",
                self.completion_tokens as f64,
                "tokens",
                Direction::NoPreference,
            ),
            number("ttft_ms", self.ttft_ms, "ms", Direction::LowerIsBetter),
            number("total_ms", self.total_ms, "ms", Direction::LowerIsBetter),
            number("decode_ms", self.decode_ms, "ms", Direction::LowerIsBetter),
            number(
                "prefill_tok_s",
                self.prefill_tok_s,
                "tok/s",
                Direction::HigherIsBetter,
            ),
            number(
                match self.prefill_mode {
                    PrefillMode::Cold => "cold_prefill_tok_s",
                    PrefillMode::Warm => "warm_prefill_tok_s",
                },
                self.prefill_tok_s,
                "tok/s",
                Direction::HigherIsBetter,
            ),
            number(
                "e2e_tok_s",
                self.e2e_tok_s,
                "tok/s",
                Direction::HigherIsBetter,
            ),
        ];
        if let Some(decode_tok_s) = self.decode_tok_s {
            obs.push(number(
                "decode_tok_s",
                decode_tok_s,
                "tok/s",
                Direction::HigherIsBetter,
            ));
        }
        if let Some(cached) = self.cached_tokens {
            obs.push(number(
                "cached_tokens",
                cached as f64,
                "tokens",
                Direction::NoPreference,
            ));
        }
        if let Some(ratio) = self.prefix_cache_hit_ratio {
            obs.push(number(
                "prefix_cache_hit_ratio",
                ratio,
                "ratio",
                Direction::NoPreference,
            ));
        }
        if let Some(reasoning) = self.reasoning_tokens {
            obs.push(number(
                "reasoning_tokens",
                reasoning as f64,
                "tokens",
                Direction::NoPreference,
            ));
        }
        if let Some(chunks) = self.sse_chunks {
            obs.push(number(
                "sse_chunks",
                chunks as f64,
                "chunks",
                Direction::NoPreference,
            ));
        }
        if let Some(ratio) = self.tokens_per_sse_chunk {
            obs.push(number(
                "tokens_per_sse_chunk",
                ratio,
                "tok/chunk",
                Direction::NoPreference,
            ));
        }
        obs
    }

    /// Builds a validated [`RunData`] record suitable for `poet_eval::store::record` and SQLite
    /// batch storage.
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
        conditions.insert(
            "prefill_mode".to_string(),
            self.prefill_mode.as_str().to_string(),
        );
        conditions.insert("token_source".to_string(), self.token_source.to_string());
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

/// Deterministic or entropy-seeded generator and uniqueness tracker for cold-prefill prefixes.
///
/// Prefixes are generated and registered strictly *before* request timing starts so prefix
/// generation never pollutes TTFT and no cold prefix can be accidentally reused across requests.
#[derive(Debug, Clone)]
pub struct ColdPrefixGenerator {
    state: u64,
    counter: u64,
    seen: BTreeSet<String>,
}

impl ColdPrefixGenerator {
    /// Creates a deterministic generator from `seed` (ideal for reproducible offline tests).
    pub fn from_seed(seed: u64) -> Self {
        Self {
            state: seed ^ 0x9e37_79b9_7f4a_7c15,
            counter: 0,
            seen: BTreeSet::new(),
        }
    }

    /// Creates a generator seeded from wall-clock nanoseconds, process ID, and a monotonic counter.
    pub fn from_system_entropy() -> Self {
        static SALT: AtomicU64 = AtomicU64::new(1);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        let pid = u64::from(std::process::id());
        let salt = SALT.fetch_add(1, Ordering::Relaxed);
        let seed =
            splitmix64(nanos ^ pid.rotate_left(17) ^ salt.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        Self::from_seed(seed)
    }

    /// Generates a fresh 128-bit random prefix token, registers it, and returns it ready to
    /// prepend to a prompt before request timing begins.
    pub fn next_prefix(&mut self) -> String {
        loop {
            self.counter = self.counter.wrapping_add(1);
            self.state = splitmix64(self.state.wrapping_add(self.counter));
            let hi = self.state;
            self.state = splitmix64(self.state.wrapping_add(0xbf58_476d_1ce4_e5b9));
            let lo = self.state;
            let prefix = format!("[cold-prefix:{hi:016x}-{lo:016x}] ");
            if self.seen.insert(prefix.clone()) {
                return prefix;
            }
        }
    }

    /// Registers a caller-supplied cold prefix, returning [`ServingError::DuplicateColdPrefix`]
    /// if the same prefix was already used in this series.
    pub fn register_prefix(&mut self, prefix: &str) -> Result<(), ServingError> {
        if self.seen.insert(prefix.to_string()) {
            Ok(())
        } else {
            Err(ServingError::DuplicateColdPrefix {
                prefix: prefix.to_string(),
            })
        }
    }

    /// Returns how many unique cold prefixes have been issued or registered so far.
    pub fn count(&self) -> usize {
        self.seen.len()
    }
}

/// Verifies that a warm-prefill prompt starts with or contains the shared `anchor` prefix.
pub fn verify_warm_prefix(prompt: &str, anchor: &str) -> Result<(), ServingError> {
    if anchor.is_empty() || !prompt.contains(anchor) {
        return Err(ServingError::MissingWarmPrefix {
            expected: anchor.to_string(),
        });
    }
    Ok(())
}

/// Policy governing concurrent `cN` serving verification.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConcurrencyPolicy {
    /// Expected number of concurrent slots (`N` in `cN`, must be `>= 1`).
    pub expected_concurrency: usize,
    /// Minimum fraction of `[first_start, last_finish]` during which all `N` streams must be
    /// simultaneously active, in `(0.0, 1.0]`.
    pub min_full_overlap_ratio: f64,
    /// When `true` and streams have non-zero decode intervals (`finish_ns > first_token_ns`),
    /// requires all `N` streams to overlap during active token generation (`[first_token_ns,
    /// finish_ns]`). Catches servers that accept `N` HTTP connections at once but silently queue
    /// them behind fewer inference slots (for example, `-np 1`).
    pub require_decode_overlap: bool,
    /// Optional prefill policy enforced on every stream in the concurrent batch.
    pub prefill_policy: Option<PrefillPolicy>,
}

impl ConcurrencyPolicy {
    /// Default policy for `expected_concurrency` slots (`min_full_overlap_ratio = 0.25` for
    /// `N > 1`, `1.0` for `N == 1`, `require_decode_overlap = true`).
    pub fn for_slots(expected_concurrency: usize) -> Self {
        Self {
            expected_concurrency,
            min_full_overlap_ratio: if expected_concurrency <= 1 { 1.0 } else { 0.25 },
            require_decode_overlap: true,
            prefill_policy: None,
        }
    }

    /// Attaches a per-stream [`PrefillPolicy`] to this concurrency policy.
    pub fn with_prefill_policy(mut self, policy: PrefillPolicy) -> Self {
        self.prefill_policy = Some(policy);
        self
    }

    /// Sets the minimum full-concurrency overlap ratio in `(0.0, 1.0]`.
    pub fn with_min_full_overlap_ratio(mut self, ratio: f64) -> Self {
        self.min_full_overlap_ratio = ratio;
        self
    }

    /// Controls whether active token-decode overlap (`[first_token_ns, finish_ns]`) is required.
    pub fn with_require_decode_overlap(mut self, required: bool) -> Self {
        self.require_decode_overlap = required;
        self
    }
}

/// One stream participating in a concurrent `cN` batch, timed on a shared monotonic clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConcurrentStream {
    /// Zero-based concurrency slot index (`0..N`).
    pub slot: usize,
    /// Monotonic start timestamp in nanoseconds relative to a shared batch epoch.
    pub start_ns: u64,
    /// Monotonic timestamp of the first token delta in nanoseconds relative to the batch epoch.
    pub first_token_ns: u64,
    /// Monotonic finish timestamp in nanoseconds relative to the batch epoch.
    pub finish_ns: u64,
    /// Authoritative token counts; `None` fails closed with [`ServingError::MissingTokenCount`].
    pub token_source: Option<TokenSource>,
    /// Observed SSE chunks (diagnostic only; never substituted for token counts).
    pub sse_chunks: Option<u64>,
    /// Prefill mode for this stream.
    pub prefill_mode: PrefillMode,
}

/// Verified aggregate metrics for a concurrent `cN` serving batch.
#[derive(Debug, Clone, PartialEq)]
pub struct ConcurrentAggregate {
    /// Concurrency level `N`.
    pub concurrency: usize,
    /// Peak simultaneously active streams observed via sweep-line analysis over `[start_ns, finish_ns]`.
    pub peak_concurrent_streams: usize,
    /// Peak streams simultaneously generating tokens over `[first_token_ns, finish_ns]`.
    pub peak_concurrent_decode_streams: usize,
    /// Fraction of `[first_start, last_finish]` where all `N` streams overlapped simultaneously.
    pub full_overlap_ratio: f64,
    /// Time-weighted average concurrency: `sum(finish_i - start_i) / (last_finish - first_start)`.
    pub effective_concurrency: f64,
    /// Total wall time from earliest stream start to latest stream finish, in milliseconds.
    pub aggregate_wall_ms: f64,
    /// Total prompt tokens across all `N` streams.
    pub total_prompt_tokens: u64,
    /// Total completion tokens across all `N` streams (strictly from server usage / tokenizer).
    pub total_completion_tokens: u64,
    /// Total cached prompt tokens across all streams when every stream reported cached tokens.
    pub total_cached_tokens: Option<u64>,
    /// Aggregate concurrent throughput: `total_completion_tokens / (aggregate_wall_ms / 1000)`.
    pub aggregate_decode_tok_s: f64,
    /// Median per-stream TTFT across the `N` streams, in milliseconds.
    pub ttft_ms_median: f64,
    /// Median per-stream decode throughput across streams with `completion_tokens > 1`, in tok/s.
    pub per_stream_decode_tok_s_median: Option<f64>,
    /// Mean tokens per SSE chunk across streams that reported SSE chunks.
    pub tokens_per_sse_chunk: Option<f64>,
    /// Token source label (`"server_usage"`, `"tokenizer"`, or `"mixed"`).
    pub token_source: &'static str,
    /// Per-stream validated metrics in input order.
    pub streams: Vec<StreamMetrics>,
}

/// Verifies concurrency-slot overlap and computes exact aggregate `cN` throughput.
///
/// Throughput is computed strictly from `total_completion_tokens / (last_finish - first_start)`,
/// never by summing independent per-stream rates. Non-overlapping or serial streams fail with
/// [`ServingError::InsufficientConcurrencyOverlap`].
pub fn verify_concurrent(
    streams: &[ConcurrentStream],
    policy: &ConcurrencyPolicy,
) -> Result<ConcurrentAggregate, ServingError> {
    if policy.expected_concurrency == 0 {
        return Err(ServingError::InvalidPolicy {
            detail: "expected_concurrency must be at least 1".to_string(),
        });
    }
    if !policy.min_full_overlap_ratio.is_finite()
        || policy.min_full_overlap_ratio <= 0.0
        || policy.min_full_overlap_ratio > 1.0
    {
        return Err(ServingError::InvalidPolicy {
            detail: format!(
                "min_full_overlap_ratio must be in (0.0, 1.0], got {}",
                policy.min_full_overlap_ratio
            ),
        });
    }
    if streams.len() != policy.expected_concurrency {
        return Err(ServingError::ConcurrencySlotCountMismatch {
            expected: policy.expected_concurrency,
            observed: streams.len(),
        });
    }

    let mut evaluated = Vec::with_capacity(streams.len());
    let mut first_start_ns = u64::MAX;
    let mut last_finish_ns = 0u64;
    let mut total_active_ns: u128 = 0;
    let mut events: Vec<(u64, i32)> = Vec::with_capacity(streams.len() * 2);
    let mut decode_events: Vec<(u64, i32)> = Vec::with_capacity(streams.len() * 2);
    let mut all_have_decode_window = true;

    for stream in streams {
        if stream.first_token_ns <= stream.start_ns {
            return Err(ServingError::InvalidTiming {
                detail: format!(
                    "slot {}: first_token_ns ({}) must be greater than start_ns ({})",
                    stream.slot, stream.first_token_ns, stream.start_ns
                ),
            });
        }
        if stream.finish_ns < stream.first_token_ns {
            return Err(ServingError::InvalidTiming {
                detail: format!(
                    "slot {}: finish_ns ({}) must be >= first_token_ns ({})",
                    stream.slot, stream.finish_ns, stream.first_token_ns
                ),
            });
        }
        let stream_policy = policy.prefill_policy.unwrap_or(PrefillPolicy {
            mode: stream.prefill_mode,
            max_cold_cached_tokens: 0,
            require_warm_cache_hit: false,
        });
        let sample = StreamSample {
            timing: StreamTiming {
                ttft_ms: (stream.first_token_ns - stream.start_ns) as f64 / 1_000_000.0,
                total_ms: (stream.finish_ns - stream.start_ns) as f64 / 1_000_000.0,
            },
            token_source: stream.token_source,
            sse_chunks: stream.sse_chunks,
            prefill_mode: stream.prefill_mode,
        };
        let metrics = evaluate_stream(&sample, &stream_policy)?;
        evaluated.push(metrics);

        first_start_ns = first_start_ns.min(stream.start_ns);
        last_finish_ns = last_finish_ns.max(stream.finish_ns);
        total_active_ns += u128::from(stream.finish_ns - stream.start_ns);
        events.push((stream.start_ns, 1));
        events.push((stream.finish_ns, -1));
        if stream.finish_ns > stream.first_token_ns {
            decode_events.push((stream.first_token_ns, 1));
            decode_events.push((stream.finish_ns, -1));
        } else {
            all_have_decode_window = false;
        }
    }

    let aggregate_wall_ns = last_finish_ns.saturating_sub(first_start_ns);
    if aggregate_wall_ns == 0 {
        return Err(ServingError::InvalidTiming {
            detail: "aggregate concurrent wall time must be > 0 ns".to_string(),
        });
    }

    let (peak_concurrent, full_overlap_ns) =
        sweep_overlap(&mut events, policy.expected_concurrency);
    let (peak_concurrent_decode, _) = if all_have_decode_window {
        sweep_overlap(&mut decode_events, policy.expected_concurrency)
    } else {
        (peak_concurrent, full_overlap_ns)
    };

    let full_overlap_ratio = full_overlap_ns as f64 / aggregate_wall_ns as f64;
    let decode_overlap_failed = policy.require_decode_overlap
        && all_have_decode_window
        && peak_concurrent_decode < policy.expected_concurrency;
    if peak_concurrent < policy.expected_concurrency
        || decode_overlap_failed
        || full_overlap_ratio < policy.min_full_overlap_ratio
        || (policy.expected_concurrency > 1 && full_overlap_ns == 0)
    {
        return Err(ServingError::InsufficientConcurrencyOverlap {
            expected_concurrency: policy.expected_concurrency,
            peak_concurrent,
            peak_concurrent_decode,
            full_overlap_ratio,
            min_overlap_ratio: policy.min_full_overlap_ratio,
        });
    }

    let total_prompt_tokens: u64 = evaluated.iter().map(|m| m.prompt_tokens).sum();
    let total_completion_tokens: u64 = evaluated.iter().map(|m| m.completion_tokens).sum();
    let total_cached_tokens = if evaluated.iter().all(|m| m.cached_tokens.is_some()) {
        Some(evaluated.iter().filter_map(|m| m.cached_tokens).sum())
    } else {
        None
    };

    let aggregate_wall_ms = aggregate_wall_ns as f64 / 1_000_000.0;
    let aggregate_decode_tok_s =
        total_completion_tokens as f64 / (aggregate_wall_ns as f64 / 1_000_000_000.0);
    let effective_concurrency = total_active_ns as f64 / aggregate_wall_ns as f64;

    let ttfts: Vec<f64> = evaluated.iter().map(|m| m.ttft_ms).collect();
    let ttft_ms_median = spread(&ttfts).map_or(0.0, |s| s.median);
    let per_stream_decodes: Vec<f64> = evaluated.iter().filter_map(|m| m.decode_tok_s).collect();
    let per_stream_decode_tok_s_median = spread(&per_stream_decodes).map(|s| s.median);

    let total_chunks: u64 = evaluated.iter().filter_map(|m| m.sse_chunks).sum();
    let tokens_per_sse_chunk =
        (total_chunks > 0).then(|| total_completion_tokens as f64 / total_chunks as f64);

    let token_source = if evaluated.iter().all(|m| m.token_source == "server_usage") {
        "server_usage"
    } else if evaluated.iter().all(|m| m.token_source == "tokenizer") {
        "tokenizer"
    } else {
        "mixed"
    };

    Ok(ConcurrentAggregate {
        concurrency: policy.expected_concurrency,
        peak_concurrent_streams: peak_concurrent,
        peak_concurrent_decode_streams: peak_concurrent_decode,
        full_overlap_ratio,
        effective_concurrency,
        aggregate_wall_ms,
        total_prompt_tokens,
        total_completion_tokens,
        total_cached_tokens,
        aggregate_decode_tok_s,
        ttft_ms_median,
        per_stream_decode_tok_s_median,
        tokens_per_sse_chunk,
        token_source,
        streams: evaluated,
    })
}

impl ConcurrentAggregate {
    /// Converts these concurrent `cN` metrics into canonical `poet-eval` observations.
    pub fn to_observations(&self) -> Vec<Observation> {
        let mut obs = vec![
            flag(COMPLETED, true),
            number(
                "concurrency",
                self.concurrency as f64,
                "streams",
                Direction::NoPreference,
            ),
            number(
                "peak_concurrent_streams",
                self.peak_concurrent_streams as f64,
                "streams",
                Direction::HigherIsBetter,
            ),
            number(
                "peak_concurrent_decode_streams",
                self.peak_concurrent_decode_streams as f64,
                "streams",
                Direction::HigherIsBetter,
            ),
            number(
                "full_overlap_ratio",
                self.full_overlap_ratio,
                "ratio",
                Direction::HigherIsBetter,
            ),
            number(
                "effective_concurrency",
                self.effective_concurrency,
                "streams",
                Direction::HigherIsBetter,
            ),
            number(
                "aggregate_wall_ms",
                self.aggregate_wall_ms,
                "ms",
                Direction::LowerIsBetter,
            ),
            number(
                "total_prompt_tokens",
                self.total_prompt_tokens as f64,
                "tokens",
                Direction::NoPreference,
            ),
            number(
                "total_completion_tokens",
                self.total_completion_tokens as f64,
                "tokens",
                Direction::NoPreference,
            ),
            number(
                "aggregate_decode_tok_s",
                self.aggregate_decode_tok_s,
                "tok/s",
                Direction::HigherIsBetter,
            ),
            number(
                "ttft_ms_median",
                self.ttft_ms_median,
                "ms",
                Direction::LowerIsBetter,
            ),
        ];
        if let Some(per_stream) = self.per_stream_decode_tok_s_median {
            obs.push(number(
                "per_stream_decode_tok_s_median",
                per_stream,
                "tok/s",
                Direction::HigherIsBetter,
            ));
        }
        if let Some(cached) = self.total_cached_tokens {
            obs.push(number(
                "total_cached_tokens",
                cached as f64,
                "tokens",
                Direction::NoPreference,
            ));
        }
        if let Some(ratio) = self.tokens_per_sse_chunk {
            obs.push(number(
                "tokens_per_sse_chunk",
                ratio,
                "tok/chunk",
                Direction::NoPreference,
            ));
        }
        obs
    }

    /// Builds a validated [`RunData`] record suitable for `poet_eval::store::record` and SQLite
    /// batch storage.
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
        conditions.insert("concurrency".to_string(), self.concurrency.to_string());
        conditions.insert("token_source".to_string(), self.token_source.to_string());
        if let Some(first) = self.streams.first() {
            if self
                .streams
                .iter()
                .all(|s| s.prefill_mode == first.prefill_mode)
            {
                conditions.insert(
                    "prefill_mode".to_string(),
                    first.prefill_mode.as_str().to_string(),
                );
            }
        }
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

fn validate_tokens(
    prompt_tokens: u64,
    completion_tokens: u64,
    cached_tokens: Option<u64>,
    policy: &PrefillPolicy,
) -> Result<(), ServingError> {
    if prompt_tokens == 0 {
        return Err(ServingError::InvalidTokenCount {
            detail: "prompt_tokens must be > 0".to_string(),
        });
    }
    if completion_tokens == 0 {
        return Err(ServingError::InvalidTokenCount {
            detail: "completion_tokens must be > 0".to_string(),
        });
    }
    if let Some(cached) = cached_tokens {
        if cached > prompt_tokens {
            return Err(ServingError::InvalidTokenCount {
                detail: format!(
                    "cached_tokens ({cached}) cannot exceed prompt_tokens ({prompt_tokens})"
                ),
            });
        }
        match policy.mode {
            PrefillMode::Cold => {
                if cached > policy.max_cold_cached_tokens {
                    return Err(ServingError::PrefixCacheHitInColdPrefill {
                        cached_tokens: cached,
                        prompt_tokens,
                        max_allowed: policy.max_cold_cached_tokens,
                    });
                }
            }
            PrefillMode::Warm => {
                if policy.require_warm_cache_hit && cached == 0 {
                    return Err(ServingError::MissingWarmCacheHit { prompt_tokens });
                }
            }
        }
    } else if policy.mode == PrefillMode::Warm && policy.require_warm_cache_hit {
        return Err(ServingError::MissingWarmCacheHit { prompt_tokens });
    }
    Ok(())
}

fn validate_timing(timing: StreamTiming) -> Result<(), ServingError> {
    if !timing.ttft_ms.is_finite() || timing.ttft_ms <= 0.0 {
        return Err(ServingError::InvalidTiming {
            detail: format!("ttft_ms must be finite and > 0, got {}", timing.ttft_ms),
        });
    }
    if !timing.total_ms.is_finite() || timing.total_ms < timing.ttft_ms {
        return Err(ServingError::InvalidTiming {
            detail: format!(
                "total_ms ({}) must be finite and >= ttft_ms ({})",
                timing.total_ms, timing.ttft_ms
            ),
        });
    }
    Ok(())
}

fn sweep_overlap(events: &mut [(u64, i32)], expected_concurrency: usize) -> (usize, u64) {
    // Sort by timestamp ascending, placing finishes (-1) before starts (+1) at equal timestamps
    // so abutting serial intervals [0, 100] and [100, 200] never falsely register overlap.
    events.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut active: i32 = 0;
    let mut peak: usize = 0;
    let mut full_overlap_ns: u64 = 0;
    let mut idx = 0;
    while idx < events.len() {
        let t = events[idx].0;
        while idx < events.len() && events[idx].0 == t {
            active += events[idx].1;
            idx += 1;
        }
        if idx < events.len() {
            let dt = events[idx].0 - t;
            if dt > 0 {
                let active_u = usize::try_from(active).unwrap_or(0);
                peak = peak.max(active_u);
                if active_u == expected_concurrency {
                    full_overlap_ns = full_overlap_ns.saturating_add(dt);
                }
            }
        }
    }
    (peak, full_overlap_ns)
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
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

fn flag(name: &str, value: bool) -> Observation {
    Observation {
        name: name.to_string(),
        value: Value::Flag(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_token_sse_chunks_do_not_skew_token_counts() {
        // Speculative / MTP decoding: 12 SSE chunks delivered 48 real completion tokens (4 tok/chunk).
        let sample = StreamSample {
            timing: StreamTiming {
                ttft_ms: 200.0,
                total_ms: 1200.0,
            },
            token_source: Some(TokenSource::ServerUsage(UsageStats {
                prompt_tokens: 1000,
                completion_tokens: 48,
                cached_tokens: Some(0),
                reasoning_tokens: Some(8),
            })),
            sse_chunks: Some(12),
            prefill_mode: PrefillMode::Cold,
        };
        let metrics = evaluate_stream(&sample, &PrefillPolicy::cold()).expect("valid cold sample");
        assert_eq!(metrics.completion_tokens, 48);
        assert_eq!(metrics.sse_chunks, Some(12));
        assert_eq!(metrics.tokens_per_sse_chunk, Some(4.0));
        // Decode uses (48 - 1) / 1.0 s = 47.0 tok/s — NOT (12 - 1) / 1.0 s = 11.0 tok/s.
        assert!((metrics.decode_tok_s.unwrap() - 47.0).abs() < 1e-9);
        assert!((metrics.prefill_tok_s - 5000.0).abs() < 1e-9);
        let run = metrics.to_run_data(
            "llm-serve",
            Some("mtp".into()),
            "b1",
            1_700_000_000_000,
            Conditions::new(),
        );
        run.validate().expect("run validates cleanly");
        assert!(run
            .observations
            .iter()
            .any(|o| o.name == "cold_prefill_tok_s"));
        assert!(!run
            .observations
            .iter()
            .any(|o| o.name == "warm_prefill_tok_s"));
    }

    #[test]
    fn missing_token_count_refuses_sse_chunk_fallback() {
        let sample = StreamSample {
            timing: StreamTiming {
                ttft_ms: 100.0,
                total_ms: 500.0,
            },
            token_source: None,
            sse_chunks: Some(25),
            prefill_mode: PrefillMode::Cold,
        };
        let err = evaluate_stream(&sample, &PrefillPolicy::cold()).expect_err("must fail closed");
        assert_eq!(err, ServingError::MissingTokenCount { sse_chunks: 25 });
    }

    #[test]
    fn prefix_cache_hit_cannot_be_reported_as_cold_prefill() {
        let sample = StreamSample {
            timing: StreamTiming {
                ttft_ms: 50.0,
                total_ms: 350.0,
            },
            token_source: Some(TokenSource::ServerUsage(UsageStats {
                prompt_tokens: 4096,
                completion_tokens: 64,
                cached_tokens: Some(3840),
                reasoning_tokens: None,
            })),
            sse_chunks: Some(32),
            prefill_mode: PrefillMode::Cold,
        };
        let err = evaluate_stream(&sample, &PrefillPolicy::cold()).expect_err("cache hit rejected");
        assert_eq!(
            err,
            ServingError::PrefixCacheHitInColdPrefill {
                cached_tokens: 3840,
                prompt_tokens: 4096,
                max_allowed: 0,
            }
        );

        // The same cached sample succeeds when explicitly classified as Warm prefill.
        let warm_sample = StreamSample {
            prefill_mode: PrefillMode::Warm,
            ..sample
        };
        let metrics =
            evaluate_stream(&warm_sample, &PrefillPolicy::warm(true)).expect("valid warm sample");
        assert!((metrics.prefix_cache_hit_ratio.unwrap() - (3840.0 / 4096.0)).abs() < 1e-9);
        let obs = metrics.to_observations();
        assert!(obs.iter().any(|o| o.name == "warm_prefill_tok_s"));
        assert!(!obs.iter().any(|o| o.name == "cold_prefill_tok_s"));
    }

    #[test]
    fn cold_prefix_generator_produces_unique_prefixes_and_rejects_reuse() {
        let mut gen = ColdPrefixGenerator::from_seed(42);
        let first = gen.next_prefix();
        let second = gen.next_prefix();
        assert_ne!(first, second);
        assert_eq!(gen.count(), 2);
        let err = gen
            .register_prefix(&first)
            .expect_err("reused prefix rejected");
        assert_eq!(err, ServingError::DuplicateColdPrefix { prefix: first });
    }

    #[test]
    fn overlapping_concurrent_streams_compute_exact_aggregate_throughput() {
        let ms = 1_000_000u64;
        // 4 concurrent streams spanning [0 ms, 1000 ms] with full overlap [50 ms, 900 ms] = 85%.
        let streams = vec![
            ConcurrentStream {
                slot: 0,
                start_ns: 0,
                first_token_ns: 100 * ms,
                finish_ns: 950 * ms,
                token_source: Some(TokenSource::ServerUsage(UsageStats {
                    prompt_tokens: 512,
                    completion_tokens: 100,
                    cached_tokens: Some(0),
                    reasoning_tokens: None,
                })),
                sse_chunks: Some(25),
                prefill_mode: PrefillMode::Cold,
            },
            ConcurrentStream {
                slot: 1,
                start_ns: 10 * ms,
                first_token_ns: 120 * ms,
                finish_ns: 900 * ms,
                token_source: Some(TokenSource::ServerUsage(UsageStats {
                    prompt_tokens: 512,
                    completion_tokens: 100,
                    cached_tokens: Some(0),
                    reasoning_tokens: None,
                })),
                sse_chunks: Some(25),
                prefill_mode: PrefillMode::Cold,
            },
            ConcurrentStream {
                slot: 2,
                start_ns: 20 * ms,
                first_token_ns: 130 * ms,
                finish_ns: 980 * ms,
                token_source: Some(TokenSource::ServerUsage(UsageStats {
                    prompt_tokens: 512,
                    completion_tokens: 100,
                    cached_tokens: Some(0),
                    reasoning_tokens: None,
                })),
                sse_chunks: Some(25),
                prefill_mode: PrefillMode::Cold,
            },
            ConcurrentStream {
                slot: 3,
                start_ns: 50 * ms,
                first_token_ns: 150 * ms,
                finish_ns: 1000 * ms,
                token_source: Some(TokenSource::ServerUsage(UsageStats {
                    prompt_tokens: 512,
                    completion_tokens: 100,
                    cached_tokens: Some(0),
                    reasoning_tokens: None,
                })),
                sse_chunks: Some(25),
                prefill_mode: PrefillMode::Cold,
            },
        ];
        let policy = ConcurrencyPolicy::for_slots(4).with_prefill_policy(PrefillPolicy::cold());
        let agg = verify_concurrent(&streams, &policy).expect("valid c4 batch");
        assert_eq!(agg.concurrency, 4);
        assert_eq!(agg.peak_concurrent_streams, 4);
        assert!((agg.full_overlap_ratio - 0.85).abs() < 1e-9);
        assert_eq!(agg.total_completion_tokens, 400);
        // 400 completion tokens over 1.0 s aggregate wall = 400.0 tok/s (exact first-start-to-last-finish).
        assert!((agg.aggregate_decode_tok_s - 400.0).abs() < 1e-9);
        assert_eq!(agg.tokens_per_sse_chunk, Some(4.0));
        let run = agg.to_run_data(
            "llm-c4",
            Some("c4".into()),
            "b1",
            1_700_000_000_000,
            Conditions::new(),
        );
        run.validate().expect("concurrent run validates cleanly");
    }

    #[test]
    fn non_overlapping_or_abutting_streams_fail_concurrent_verification() {
        let ms = 1_000_000u64;
        // Two streams that abut at t=500 ms: [0, 500] and [500, 1000] — strictly serial!
        let serial = vec![
            ConcurrentStream {
                slot: 0,
                start_ns: 0,
                first_token_ns: 50 * ms,
                finish_ns: 500 * ms,
                token_source: Some(TokenSource::Tokenizer {
                    prompt_tokens: 128,
                    completion_tokens: 50,
                    cached_tokens: Some(0),
                }),
                sse_chunks: Some(50),
                prefill_mode: PrefillMode::Cold,
            },
            ConcurrentStream {
                slot: 1,
                start_ns: 500 * ms,
                first_token_ns: 550 * ms,
                finish_ns: 1000 * ms,
                token_source: Some(TokenSource::Tokenizer {
                    prompt_tokens: 128,
                    completion_tokens: 50,
                    cached_tokens: Some(0),
                }),
                sse_chunks: Some(50),
                prefill_mode: PrefillMode::Cold,
            },
        ];
        let err = verify_concurrent(&serial, &ConcurrencyPolicy::for_slots(2))
            .expect_err("serial streams must fail c2 verification");
        match err {
            ServingError::InsufficientConcurrencyOverlap {
                expected_concurrency: 2,
                peak_concurrent: 1,
                full_overlap_ratio,
                ..
            } => assert_eq!(full_overlap_ratio, 0.0),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn partially_overlapping_three_streams_fail_when_only_two_overlap() {
        let ms = 1_000_000u64;
        // Stream 0: [0, 400], Stream 1: [200, 700], Stream 2: [500, 1000] -> peak = 2 < 3!
        let streams = vec![
            ConcurrentStream {
                slot: 0,
                start_ns: 0,
                first_token_ns: 50 * ms,
                finish_ns: 400 * ms,
                token_source: Some(TokenSource::Tokenizer {
                    prompt_tokens: 128,
                    completion_tokens: 30,
                    cached_tokens: Some(0),
                }),
                sse_chunks: None,
                prefill_mode: PrefillMode::Cold,
            },
            ConcurrentStream {
                slot: 1,
                start_ns: 200 * ms,
                first_token_ns: 250 * ms,
                finish_ns: 700 * ms,
                token_source: Some(TokenSource::Tokenizer {
                    prompt_tokens: 128,
                    completion_tokens: 30,
                    cached_tokens: Some(0),
                }),
                sse_chunks: None,
                prefill_mode: PrefillMode::Cold,
            },
            ConcurrentStream {
                slot: 2,
                start_ns: 500 * ms,
                first_token_ns: 550 * ms,
                finish_ns: 1000 * ms,
                token_source: Some(TokenSource::Tokenizer {
                    prompt_tokens: 128,
                    completion_tokens: 30,
                    cached_tokens: Some(0),
                }),
                sse_chunks: None,
                prefill_mode: PrefillMode::Cold,
            },
        ];
        let err = verify_concurrent(&streams, &ConcurrencyPolicy::for_slots(3))
            .expect_err("peak=2 must fail c3 verification");
        match err {
            ServingError::InsufficientConcurrencyOverlap {
                expected_concurrency: 3,
                peak_concurrent: 2,
                ..
            } => {}
            other => panic!("unexpected error: {other:?}"),
        }
    }
}
