//! End-to-end offline positive and negative control tests for LLM-serving sanity, needle,
//! power-source, and neighboring-control acceptance gates
//! (ADR `chrysopoet/eval/llm-serving-methodology-guards`, claim `c2`).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use poet_eval::domain::{Conditions, Direction, Value};
use poet_eval::serving::{ColdPrefixGenerator, PrefillMode, PrefillPolicy};
use poet_eval::serving_gates::{
    check_power_snapshots, check_response_sanity, evaluate_neighbor_triad,
    parse_linux_power_supply_online, parse_pmset_batt_output, NeedleSuiteConfig,
    NeedleSuiteGenerator, NeighborTriad, NeighborTriadPolicy, PowerPolicy, PowerSnapshot,
    PowerSource, ResponseSanityPolicy, SecondaryMetricCap, ServingGateError, ShingleLoopPolicy,
    TriadSnapshot,
};
use poet_eval::store::{record, Filter};
use poet_eval::summary::{summarise, Runs};
use poet_eval_http::Client;
use poet_eval_runner::llm::{
    observe_llm_request, observe_needle_suite, prepare_llm_request, LlmObserveError,
    LlmRequestConfig,
};
use poet_eval_sqlite::SqliteStore;
use serde_json::json;

/// Reads an HTTP/1.1 request body from `stream`.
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
            let mut content_len = 0usize;
            for line in head.lines().skip(1) {
                if let Some((k, v)) = line.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
            }
            let body_start = end + 4;
            buf = buf.split_off(body_start);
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
    buf.truncate(length);
    buf
}

fn send_sse_completion(stream: &mut TcpStream, text: &str, finish_reason: &str, comp_tokens: u64) {
    let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
    let _ = stream.write_all(header.as_bytes());
    let delta_evt = json!({
        "choices": [{
            "index": 0,
            "delta": {"content": text},
            "finish_reason": finish_reason
        }]
    })
    .to_string();
    let usage_evt = json!({
        "choices": [],
        "usage": {
            "prompt_tokens": 512,
            "completion_tokens": comp_tokens,
            "prompt_tokens_details": {"cached_tokens": 0}
        }
    })
    .to_string();
    let _ = write!(
        stream,
        "data: {delta_evt}\n\ndata: {usage_evt}\n\ndata: [DONE]\n\n"
    );
    let _ = stream.flush();
}

/// Extracts the embedded `NDL-XXXX-XXXX-XXXX` code from the request body JSON for positive controls.
fn extract_needle_code(body: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(body);
    let idx = text.find("NDL-")?;
    text.get(idx..idx + 18).map(ToString::to_string)
}

#[test]
fn three_depth_needle_suite_over_http_passes_exact_recall_and_rejects_miss_or_truncation() {
    // 1. Positive control: mock server echoes the embedded code at all 3 depths with finish_reason="stop".
    let ok_listener = TcpListener::bind("127.0.0.1:0").expect("bind needle positive mock");
    let ok_url = format!(
        "http://{}/v1/chat/completions",
        ok_listener.local_addr().unwrap()
    );
    let ok_server = thread::spawn(move || {
        for _ in 0..3 {
            let Ok((mut stream, _)) = ok_listener.accept() else {
                break;
            };
            let body = read_http_body(&mut stream);
            let code = extract_needle_code(&body).expect("prompt must embed unique needle code");
            send_sse_completion(&mut stream, &code, "stop", 8);
        }
    });

    let mut needle_gen = NeedleSuiteGenerator::from_seed(2027);
    let needle_cfg = NeedleSuiteConfig::three_depth(160);
    let prompts = needle_gen
        .generate_suite(&needle_cfg)
        .expect("generate 3-depth needle suite");
    let mut cold_gen = ColdPrefixGenerator::from_seed(9001);
    let client = Client::new();
    let base_body = json!({
        "model": "local-test-model",
        "stream": true,
        "messages": [{"role": "user", "content": ""}]
    });
    let sanity = ResponseSanityPolicy::default().with_require_finish_reason(true);

    let (verdict, replies) = observe_needle_suite(
        &client,
        &ok_url,
        &base_body,
        &prompts,
        &needle_cfg,
        &PrefillPolicy::cold(),
        Some(&sanity),
        &mut cold_gen,
        Duration::from_secs(5),
        None,
    )
    .expect("all 3 needle depths must pass over HTTP/SSE");
    ok_server.join().expect("positive needle server finished");

    assert_eq!(verdict.passed, 3);
    assert_eq!(verdict.total, 3);
    assert_eq!(replies.len(), 3);
    assert!(replies
        .iter()
        .all(|r| r.finish_reason.as_deref() == Some("stop")));

    // Persist needle verdict into poet-eval-sqlite and verify query round-trip.
    let mut store = SqliteStore::in_memory().expect("open sqlite");
    let mut cond = Conditions::new();
    cond.insert("batch".into(), "batch-gates-01".into());
    let run = verdict.to_run_data(
        "llm-needle-3depth",
        Some("cand-a".into()),
        "batch-gates-01",
        1_700_000_000_000,
        cond,
    );
    let run_id = record(&mut store, run).expect("record needle verdict");
    let saved = store.get(run_id).expect("read back needle run");
    assert_eq!(
        saved
            .data
            .observations
            .iter()
            .find(|o| o.name == "needle_gate_passed")
            .map(|o| &o.value),
        Some(&Value::Flag(true))
    );

    // 2. Negative control: mock server misses the middle depth (returns wrong code) and truncates depth 2.
    let bad_listener = TcpListener::bind("127.0.0.1:0").expect("bind needle negative mock");
    let bad_url = format!(
        "http://{}/v1/chat/completions",
        bad_listener.local_addr().unwrap()
    );
    let req_idx = Arc::new(AtomicUsize::new(0));
    let req_idx_srv = Arc::clone(&req_idx);
    let bad_server = thread::spawn(move || {
        for _ in 0..3 {
            let Ok((mut stream, _)) = bad_listener.accept() else {
                break;
            };
            let body = read_http_body(&mut stream);
            let code = extract_needle_code(&body).expect("prompt must embed code");
            match req_idx_srv.fetch_add(1, Ordering::SeqCst) {
                0 => send_sse_completion(&mut stream, &code, "stop", 8),
                1 => send_sse_completion(&mut stream, "NDL-0000-0000-0000", "stop", 8),
                _ => send_sse_completion(&mut stream, &code, "length", 8),
            }
        }
    });

    let err = observe_needle_suite(
        &client,
        &bad_url,
        &base_body,
        &prompts,
        &needle_cfg,
        &PrefillPolicy::cold(),
        Some(&sanity),
        &mut cold_gen,
        Duration::from_secs(5),
        None,
    )
    .expect_err("missed and truncated needle depths must fail closed");
    bad_server.join().expect("negative needle server finished");

    assert!(matches!(
        err,
        LlmObserveError::Gate(ServingGateError::NeedleRetrievalFailed {
            passed: 1,
            total: 3,
            required: 3,
            ref failed_depths
        }) if failed_depths == &[1, 2]
    ));
}

#[test]
fn shingle_loop_detection_catches_degenerate_sse_output_over_http() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind shingle mock");
    let url = format!(
        "http://{}/v1/chat/completions",
        listener.local_addr().unwrap()
    );
    let server = thread::spawn(move || {
        for i in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let _ = read_http_body(&mut stream);
            if i == 0 {
                let good = "KV cache quantization reduces memory traffic during autoregressive decoding \
                            while attention sinks preserve long-range retrieval across deep context windows.";
                send_sse_completion(&mut stream, good, "stop", 24);
            } else {
                let loop_text = "please verify the configuration parameters before restarting the server instance "
                    .repeat(5);
                send_sse_completion(&mut stream, &loop_text, "stop", 50);
            }
        }
    });

    let client = Client::new();
    let mut cold_gen = ColdPrefixGenerator::from_seed(31415);
    let sanity = ResponseSanityPolicy::default()
        .with_require_finish_reason(true)
        .with_shingle_policy(Some(ShingleLoopPolicy::default()));

    let req1 = prepare_llm_request(
        &LlmRequestConfig::new(
            &url,
            json!({"model": "m", "stream": true, "prompt": "explain kv quant"}),
            PrefillMode::Cold,
        ),
        Some(&mut cold_gen),
    )
    .expect("prepare req1");
    let reply1 = observe_llm_request(
        &client,
        &req1,
        &PrefillPolicy::cold(),
        Duration::from_secs(5),
        None,
    )
    .expect("observe clean reply");
    check_response_sanity(&reply1.to_response_sample(), &sanity)
        .expect("clean reply passes shingle loop gate");

    let req2 = prepare_llm_request(
        &LlmRequestConfig::new(
            &url,
            json!({"model": "m", "stream": true, "prompt": "explain kv quant again"}),
            PrefillMode::Cold,
        ),
        Some(&mut cold_gen),
    )
    .expect("prepare req2");
    let reply2 = observe_llm_request(
        &client,
        &req2,
        &PrefillPolicy::cold(),
        Duration::from_secs(5),
        None,
    )
    .expect("observe looped reply");
    let err = check_response_sanity(&reply2.to_response_sample(), &sanity)
        .expect_err("repeating shingle loop must be rejected");
    server.join().expect("shingle mock finished");

    assert!(matches!(
        err,
        ServingGateError::ShingleLoopDetected {
            kind: "word_shingle_count",
            max_occurrences: 5,
            ..
        }
    ));
}

#[test]
fn power_source_and_neighbor_triad_gates_enforce_ac_and_drift_caps_with_sqlite_persistence() {
    // 1. Power-source positive and negative controls (macOS pmset + Linux sysfs parsers).
    let ac_before = PowerSnapshot::new(
        parse_pmset_batt_output("Now drawing from 'AC Power'\n -InternalBattery-0 100%; charged;"),
        10_000,
    );
    let ac_after = PowerSnapshot::new(parse_linux_power_supply_online("1\n"), 20_000);
    let power_ok = check_power_snapshots(&[ac_before.clone(), ac_after], &PowerPolicy::default())
        .expect("steady AC must pass");
    assert!(power_ok.on_ac);

    let batt_after = PowerSnapshot::new(
        parse_pmset_batt_output("Now drawing from 'Battery Power'\n -InternalBattery-0 82%;"),
        20_000,
    );
    assert_eq!(
        check_power_snapshots(&[ac_before, batt_after], &PowerPolicy::default()),
        Err(ServingGateError::PowerSourceTransition {
            from: PowerSource::Ac,
            to: PowerSource::Battery,
            at_index: 1,
        })
    );

    // 2. Serialized control -> candidate -> control triad positive & negative controls.
    let policy = NeighborTriadPolicy::new("decode_tok_s", Direction::HigherIsBetter, 3.0)
        .with_max_control_drift_pct(3.0)
        .with_secondary_cap(SecondaryMetricCap::new(
            "cold_prefill_tok_s",
            Direction::HigherIsBetter,
            3.0,
        ))
        .with_secondary_cap(SecondaryMetricCap::new(
            "needle_retrieval_rate",
            Direction::HigherIsBetter,
            0.0,
        ));

    let triad = NeighborTriad {
        control_before: TriadSnapshot::new("control_before", 10_000, 11_000)
            .with_metric("decode_tok_s", 40.0)
            .with_metric("cold_prefill_tok_s", 800.0)
            .with_metric("needle_retrieval_rate", 1.0),
        candidate: TriadSnapshot::new("candidate", 11_000, 12_000)
            .with_metric("decode_tok_s", 44.0) // +9.45% over 40.2 midpoint
            .with_metric("cold_prefill_tok_s", 784.0) // -2.0% (within 3% cap)
            .with_metric("needle_retrieval_rate", 1.0),
        control_after: TriadSnapshot::new("control_after", 12_000, 13_000)
            .with_metric("decode_tok_s", 40.4) // 1.0% control drift
            .with_metric("cold_prefill_tok_s", 800.0)
            .with_metric("needle_retrieval_rate", 1.0),
    };

    let verdict =
        evaluate_neighbor_triad(&triad, &policy).expect("clean serialized triad must pass");

    // Persist triad verdict into SqliteStore and verify summary query.
    let mut store = SqliteStore::in_memory().expect("open sqlite");
    let run = verdict.to_run_data(
        "llm-triad-gate",
        Some("cand-kv-q8".into()),
        "batch-triad-01",
        13_000,
        Conditions::new(),
    );
    record(&mut store, run).expect("record triad verdict");
    let runs = store
        .list(&Filter {
            measurement: Some("llm-triad-gate".into()),
            ..Filter::default()
        })
        .expect("list triad runs");
    let summary = summarise(&runs, "primary_improvement_pct", Runs::Completed)
        .expect("summarise triad verdicts");
    assert_eq!(summary.len(), 1);
    assert!(summary[0].number.as_ref().unwrap().spread.median > 9.0);

    // Negative control A: thermal drift between neighboring controls > 3% invalidates triad.
    let mut drifted = triad.clone();
    drifted
        .control_after
        .metrics
        .insert("decode_tok_s".into(), 38.0); // 5.0% drift
    assert!(matches!(
        evaluate_neighbor_triad(&drifted, &policy),
        Err(ServingGateError::ControlDriftExceeded { .. })
    ));

    // Negative control B: secondary metric (cold_prefill_tok_s) regresses 4% > 3% cap.
    let mut regressed = triad;
    regressed
        .candidate
        .metrics
        .insert("cold_prefill_tok_s".into(), 768.0); // -4.0% regression
    assert!(matches!(
        evaluate_neighbor_triad(&regressed, &policy),
        Err(ServingGateError::SecondaryMetricRegression { ref metric, .. })
            if metric == "cold_prefill_tok_s"
    ));
}
