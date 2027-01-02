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

mod concurrency;
mod prefix;
mod stream;
#[cfg(test)]
mod tests;

use std::fmt;

use crate::domain::{Direction, Observation, Value};

pub use concurrency::{
    verify_concurrent, ConcurrencyPolicy, ConcurrentAggregate, ConcurrentStream,
};
pub use prefix::{verify_warm_prefix, ColdPrefixGenerator};
pub use stream::{evaluate_stream, StreamMetrics, StreamSample};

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
                write!(
                    f,
                    "warm-prefill prompt does not contain shared prefix '{expected}'"
                )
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

pub(crate) fn number(name: &str, value: f64, unit: &str, better: Direction) -> Observation {
    Observation {
        name: name.to_string(),
        value: Value::Number {
            value,
            unit: unit.to_string(),
            better,
        },
    }
}

pub(crate) fn flag(name: &str, value: bool) -> Observation {
    Observation {
        name: name.to_string(),
        value: Value::Flag(value),
    }
}
