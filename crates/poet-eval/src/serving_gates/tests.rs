use std::collections::BTreeSet;

use super::*;
use crate::domain::{Conditions, Direction};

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
    let err = detect_shingle_loop(&char_loop, &policy).expect_err("char shingle loop must fail");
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
        check_response_sanity(&truncated, &ResponseSanityPolicy::fixed_length_benchmark()).is_ok()
    );
}

#[test]
fn power_gate_accepts_steady_ac_and_rejects_battery_transitions_unknown_and_thermal() {
    let policy = PowerPolicy::default();

    // Parsers for macOS pmset and Linux sysfs.
    assert_eq!(
        parse_pmset_batt_output("Now drawing from 'AC Power'\n -InternalBattery-0 100%; charged;"),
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
