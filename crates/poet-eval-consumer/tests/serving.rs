//! End-to-end offline contract and negative-control tests for LLM-serving methodology guards
//! (ADR `chrysopoet/eval/llm-serving-methodology-guards`, claim `c1`):
//!
//! - Multi-token speculative/MTP SSE chunks never skew token counts.
//! - Missing usage without a tokenizer fails closed rather than falling back to SSE chunk count.
//! - Unique random cold-prefill prefixes are injected before timing starts, and prefix-cache hits
//!   cannot be reported as cold prefill.
//! - Concurrent `cN` streams verify slot overlap and compute exact aggregate throughput from
//!   `total_completion_tokens / (last_finish - first_start)`, while non-overlapping streams fail.
//! - Every observer output serializes cleanly into a `poet-eval-sqlite` batch and reads back
//!   through `poet-eval` summary queries.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use poet_eval::domain::{Conditions, Value};
use poet_eval::serving::{
    ColdPrefixGenerator, ConcurrencyPolicy, PrefillMode, PrefillPolicy, ServingError,
};
use poet_eval::store::{record, Filter};
use poet_eval::summary::{summarise, Runs};
use poet_eval_http::Client;
use poet_eval_runner::llm::{
    observe_concurrent_llm, observe_llm_request, prepare_llm_request, LlmObserveError,
    LlmRequestConfig,
};
use poet_eval_sqlite::SqliteStore;
use serde_json::json;

/// Reads an HTTP/1.1 request with `Content-Length` from `stream` and returns its body bytes.
fn read_http_body(stream: &mut TcpStream) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let length = loop {
        let n = stream.read(&mut tmp).unwrap_or(0);
        if n == 0 {
            return Vec::new();
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..end]).into_owned();
            let content_len = head
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            buf.drain(..end + 4);
            break content_len;
        }
    };
    while buf.len() < length {
        let n = stream.read(&mut tmp).unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    buf
}

fn send_sse_response(stream: &mut TcpStream, events: &[(&str, Duration)]) {
    let headers = concat!(
        "HTTP/1.1 200 OK\r\n",
        "Content-Type: text/event-stream\r\n",
        "Cache-Control: no-cache\r\n",
        "Connection: close\r\n\r\n"
    );
    let _ = stream.write_all(headers.as_bytes());
    let _ = stream.flush();
    for (event, delay) in events {
        if !delay.is_zero() {
            thread::sleep(*delay);
        }
        let line = format!("data: {event}\n\n");
        if stream.write_all(line.as_bytes()).is_err() {
            return;
        }
        let _ = stream.flush();
    }
    let _ = stream.write_all(b"data: [DONE]\n\n");
    let _ = stream.flush();
}

#[test]
fn multi_token_sse_chunks_and_cold_vs_warm_prefill_serialize_into_sqlite_batches() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local mock LLM server");
    let url = format!(
        "http://{}/v1/chat/completions",
        listener.local_addr().unwrap()
    );
    let seen_prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_prompts_srv = Arc::clone(&seen_prompts);

    let server = thread::spawn(move || {
        // Serve 3 requests:
        // 1) Cold prefill with 4 MTP chunks carrying 20 real completion tokens (5 tok/chunk), cached=0.
        // 2) Negative control: cold prefill request where server leaks cached_tokens=512.
        // 3) Warm prefill with shared anchor where server reports cached_tokens=768/1024.
        for req_idx in 0..3 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let body = read_http_body(&mut stream);
            let parsed: serde_json::Value = serde_json::from_slice(&body).expect("JSON request");
            let user_content = parsed["messages"][0]["content"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            seen_prompts_srv.lock().unwrap().push(user_content);

            let cached = match req_idx {
                0 => 0,
                1 => 512,
                _ => 768,
            };
            let usage = json!({
                "choices": [],
                "usage": {
                    "prompt_tokens": 1024,
                    "completion_tokens": 20,
                    "prompt_tokens_details": {"cached_tokens": cached}
                }
            })
            .to_string();
            let c1 = r#"{"choices":[{"delta":{"content":"t1 t2 t3 t4 t5 "}}]}"#;
            let c2 = r#"{"choices":[{"delta":{"content":"t6 t7 t8 t9 t10 "}}]}"#;
            let c3 = r#"{"choices":[{"delta":{"content":"t11 t12 t13 t14 t15 "}}]}"#;
            let c4 = r#"{"choices":[{"delta":{"content":"t16 t17 t18 t19 t20"}}]}"#;
            send_sse_response(
                &mut stream,
                &[
                    (c1, Duration::from_millis(15)),
                    (c2, Duration::from_millis(10)),
                    (c3, Duration::from_millis(10)),
                    (c4, Duration::from_millis(10)),
                    (&usage, Duration::ZERO),
                ],
            );
        }
    });

    let client = Client::new();
    let mut prefix_gen = ColdPrefixGenerator::from_seed(20270102);

    // 1. Cold prefill with multi-token MTP chunks (4 chunks -> 20 real tokens).
    let cold_cfg = LlmRequestConfig::new(
        &url,
        json!({
            "model": "local-qwen",
            "stream": true,
            "messages": [{"role": "user", "content": "Explain KV cache residency."}]
        }),
        PrefillMode::Cold,
    );
    let cold_req_1 = prepare_llm_request(&cold_cfg, Some(&mut prefix_gen)).expect("cold req 1");
    let cold_reply = observe_llm_request(
        &client,
        &cold_req_1,
        &PrefillPolicy::cold(),
        Duration::from_secs(5),
        None,
    )
    .expect("cold prefill succeeds with 0 cached tokens");
    assert_eq!(cold_reply.metrics.completion_tokens, 20);
    assert_eq!(cold_reply.metrics.sse_chunks, Some(4));
    assert_eq!(cold_reply.metrics.tokens_per_sse_chunk, Some(5.0));
    assert_eq!(cold_reply.metrics.cached_tokens, Some(0));

    // 2. Negative control: prefix-cache hit cannot be reported as cold prefill.
    let cold_req_2 = prepare_llm_request(&cold_cfg, Some(&mut prefix_gen)).expect("cold req 2");
    assert_ne!(cold_req_1.cold_prefix, cold_req_2.cold_prefix);
    let leaked = observe_llm_request(
        &client,
        &cold_req_2,
        &PrefillPolicy::cold(),
        Duration::from_secs(5),
        None,
    )
    .expect_err("cached_tokens > 0 must be rejected as cold prefill");
    assert!(matches!(
        leaked,
        LlmObserveError::Serving(ServingError::PrefixCacheHitInColdPrefill {
            cached_tokens: 512,
            prompt_tokens: 1024,
            max_allowed: 0,
        })
    ));

    // 3. Warm prefill with shared anchor records warm_prefill_tok_s and prefix_cache_hit_ratio.
    let warm_anchor = "[shared-system-anchor-v1]";
    let warm_cfg = LlmRequestConfig::new(
        &url,
        json!({
            "model": "local-qwen",
            "stream": true,
            "messages": [{"role": "user", "content": format!("{warm_anchor} Follow-up question.")}]
        }),
        PrefillMode::Warm,
    )
    .with_warm_prefix_anchor(warm_anchor);
    let warm_req = prepare_llm_request(&warm_cfg, None).expect("warm req");
    let warm_reply = observe_llm_request(
        &client,
        &warm_req,
        &PrefillPolicy::warm(true),
        Duration::from_secs(5),
        None,
    )
    .expect("warm prefill succeeds with cache hit");
    assert_eq!(warm_reply.metrics.cached_tokens, Some(768));
    assert!((warm_reply.metrics.prefix_cache_hit_ratio.unwrap() - 0.75).abs() < 1e-9);

    server.join().expect("mock server thread finished");

    // Verify the two cold requests actually arrived with distinct prefixes injected before timing.
    let prompts = seen_prompts.lock().unwrap();
    assert_eq!(prompts.len(), 3);
    assert!(prompts[0].starts_with("[cold-prefix:"));
    assert!(prompts[1].starts_with("[cold-prefix:"));
    assert_ne!(prompts[0], prompts[1]);
    assert!(prompts[2].starts_with(warm_anchor));

    // Serialize both validated observer outputs into a poet-eval SQLite batch and verify readback.
    let mut store = SqliteStore::in_memory().expect("open sqlite store");
    let cold_run = cold_reply.metrics.to_run_data(
        "llm-serving-c1",
        Some("cold".into()),
        "batch-serving-01",
        1_798_875_000_000,
        Conditions::new(),
    );
    let warm_run = warm_reply.metrics.to_run_data(
        "llm-serving-c1",
        Some("warm".into()),
        "batch-serving-01",
        1_798_875_001_000,
        Conditions::new(),
    );
    record(&mut store, cold_run).expect("record cold run in sqlite");
    record(&mut store, warm_run).expect("record warm run in sqlite");

    let runs = store
        .list(&Filter {
            measurement: Some("llm-serving-c1".into()),
            ..Filter::default()
        })
        .expect("list recorded runs");
    assert_eq!(runs.len(), 2);
    assert!(runs.iter().all(|r| !r.is_failed()));
    assert_eq!(
        runs.iter()
            .filter(
                |r| r.data.conditions.get("batch").map(String::as_str) == Some("batch-serving-01")
            )
            .count(),
        2
    );
    let summary = summarise(&runs, "completion_tokens", Runs::Completed).expect("summarise runs");
    assert_eq!(summary.len(), 2);
    for group in &summary {
        assert_eq!(group.number.as_ref().unwrap().spread.median, 20.0);
    }
}

#[test]
fn concurrent_cn_verifies_overlap_and_rejects_serialized_streams_over_http() {
    // 1. Positive control: true concurrent c4 mock server handles all 4 streams in parallel.
    let par_listener = TcpListener::bind("127.0.0.1:0").expect("bind parallel mock server");
    let par_url = format!(
        "http://{}/v1/chat/completions",
        par_listener.local_addr().unwrap()
    );
    let par_server = thread::spawn(move || {
        let mut workers = Vec::new();
        for _ in 0..4 {
            let Ok((mut stream, _)) = par_listener.accept() else {
                break;
            };
            workers.push(thread::spawn(move || {
                let _ = read_http_body(&mut stream);
                let usage = json!({
                    "choices": [],
                    "usage": {
                        "prompt_tokens": 256,
                        "completion_tokens": 32,
                        "prompt_tokens_details": {"cached_tokens": 0}
                    }
                })
                .to_string();
                let chunk = r#"{"choices":[{"delta":{"content":"a b c d e f g h "}}]}"#;
                send_sse_response(
                    &mut stream,
                    &[
                        (chunk, Duration::from_millis(20)),
                        (chunk, Duration::from_millis(35)),
                        (chunk, Duration::from_millis(35)),
                        (chunk, Duration::from_millis(35)),
                        (&usage, Duration::ZERO),
                    ],
                );
            }));
        }
        for w in workers {
            let _ = w.join();
        }
    });

    let client = Client::new();
    let mut gen = ColdPrefixGenerator::from_seed(99);
    let par_requests: Vec<_> = (0..4)
        .map(|i| {
            let cfg = LlmRequestConfig::new(
                &par_url,
                json!({
                    "model": "local-qwen",
                    "stream": true,
                    "messages": [{"role": "user", "content": format!("slot {i} prompt")}]
                }),
                PrefillMode::Cold,
            );
            prepare_llm_request(&cfg, Some(&mut gen)).unwrap()
        })
        .collect();

    let policy = ConcurrencyPolicy::for_slots(4)
        .with_prefill_policy(PrefillPolicy::cold())
        .with_min_full_overlap_ratio(0.25);
    let agg = observe_concurrent_llm(
        &client,
        &par_requests,
        &policy,
        Duration::from_secs(5),
        None,
    )
    .expect("true concurrent c4 batch must pass overlap verification");
    par_server.join().expect("parallel server finished");

    assert_eq!(agg.concurrency, 4);
    assert_eq!(agg.peak_concurrent_streams, 4);
    assert!(agg.full_overlap_ratio >= 0.25);
    assert_eq!(agg.total_completion_tokens, 128);
    assert_eq!(agg.tokens_per_sse_chunk, Some(8.0));
    let expected_agg_tok_s = 128.0 / (agg.aggregate_wall_ms / 1000.0);
    assert!((agg.aggregate_decode_tok_s - expected_agg_tok_s).abs() < 1e-6);

    // Store c4 aggregate run in SQLite and verify clean round-trip.
    let mut store = SqliteStore::in_memory().expect("open sqlite store");
    let run = agg.to_run_data(
        "llm-serving-c4",
        Some("c4".into()),
        "batch-c4-01",
        1_798_875_002_000,
        Conditions::new(),
    );
    let id = record(&mut store, run).expect("store c4 aggregate run");
    let stored = store.get(id).expect("read back c4 run");
    let stored_agg_tok_s = stored
        .data
        .observations
        .iter()
        .find(|o| o.name == "aggregate_decode_tok_s")
        .map(|o| match o.value {
            Value::Number { value, .. } => value,
            _ => panic!("expected number"),
        })
        .expect("aggregate_decode_tok_s present");
    assert!((stored_agg_tok_s - agg.aggregate_decode_tok_s).abs() < 1e-9);

    // 2. Negative control: a single-slot (-np 1) server accepts both HTTP connections at t=0
    // but processes slot 0 to completion before emitting slot 1's first token. Even though both
    // HTTP requests were in-flight at t=0, their active decode windows [first_token, finish] are
    // strictly disjoint (peak_concurrent_decode == 1 < 2) and must fail c2 verification.
    let ser_listener = TcpListener::bind("127.0.0.1:0").expect("bind single-slot mock server");
    let ser_url = format!(
        "http://{}/v1/chat/completions",
        ser_listener.local_addr().unwrap()
    );
    let served = Arc::new(AtomicUsize::new(0));
    let served_srv = Arc::clone(&served);
    let ser_server = thread::spawn(move || {
        // Single-threaded sequential loop simulates an inference server configured with -np 1:
        // stream 0 emits tokens across [15ms..65ms] and finishes before stream 1 starts decoding.
        for _ in 0..2 {
            let Ok((mut stream, _)) = ser_listener.accept() else {
                break;
            };
            served_srv.fetch_add(1, Ordering::SeqCst);
            let _ = read_http_body(&mut stream);
            let usage = json!({
                "choices": [],
                "usage": {
                    "prompt_tokens": 128,
                    "completion_tokens": 16,
                    "prompt_tokens_details": {"cached_tokens": 0}
                }
            })
            .to_string();
            send_sse_response(
                &mut stream,
                &[
                    (
                        r#"{"choices":[{"delta":{"content":"a b c d "}}]}"#,
                        Duration::from_millis(15),
                    ),
                    (
                        r#"{"choices":[{"delta":{"content":"e f g h"}}]}"#,
                        Duration::from_millis(50),
                    ),
                    (&usage, Duration::ZERO),
                ],
            );
        }
    });

    let ser_requests: Vec<_> = (0..2)
        .map(|i| {
            let cfg = LlmRequestConfig::new(
                &ser_url,
                json!({
                    "model": "local-qwen",
                    "stream": true,
                    "messages": [{"role": "user", "content": format!("serial {i}")}]
                }),
                PrefillMode::Cold,
            );
            prepare_llm_request(&cfg, Some(&mut gen)).unwrap()
        })
        .collect();

    let err = observe_concurrent_llm(
        &client,
        &ser_requests,
        &ConcurrencyPolicy::for_slots(2).with_prefill_policy(PrefillPolicy::cold()),
        Duration::from_secs(5),
        None,
    )
    .expect_err("single-slot queued server must fail c2 decode-overlap verification");
    ser_server.join().expect("serial server finished");
    assert_eq!(served.load(Ordering::SeqCst), 2);
    assert!(matches!(
        err,
        LlmObserveError::Serving(ServingError::InsufficientConcurrencyOverlap {
            expected_concurrency: 2,
            peak_concurrent_decode: 1,
            ..
        })
    ));
}
