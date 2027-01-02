use crate::domain::{Conditions, Direction, Observation, RunData, COMPLETED};
use crate::workflow::BATCH;

use super::{flag, number, PrefillMode, PrefillPolicy, ServingError, StreamTiming, TokenSource};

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
