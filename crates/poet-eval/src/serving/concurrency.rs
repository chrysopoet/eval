use crate::domain::{Conditions, Direction, Observation, RunData, COMPLETED};
use crate::summary::spread;
use crate::workflow::BATCH;

use super::{
    evaluate_stream, flag, number, PrefillMode, PrefillPolicy, ServingError, StreamMetrics,
    StreamSample, StreamTiming, TokenSource,
};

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
