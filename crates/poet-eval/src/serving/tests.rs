use super::*;
use crate::domain::Conditions;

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
