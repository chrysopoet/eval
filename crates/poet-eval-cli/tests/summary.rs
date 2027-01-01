//! End-to-end tests for `summary`, `report`, bounds, and selection diagnostics.

mod common;

use std::process::Output;

use common::*;

#[test]
fn summary_reports_the_spread_of_each_group() {
    let store = Store::new("summary");
    for value in [1.0, 2.0, 3.0] {
        store.record_ms("cold-load", "g1", value);
    }
    let summary = store.run(
        &[
            "summary",
            "--measurement",
            "cold-load",
            "--observation",
            "prompt_ms",
        ],
        "",
    );
    let text = stdout(&summary);
    assert_eq!(code(&summary), Some(0));
    assert!(
        text.starts_with(
            "prompt_ms\n  g1\truns=3\tn=3\tmin=1\tmedian=2\tmax=3\tms (lower is better)"
        ),
        "{text}"
    );
}

#[test]
fn summary_needs_a_measurement() {
    let store = Store::new("needs-measurement");
    let refused = store.run(&["summary", "--observation", "prompt_ms"], "");
    assert_eq!(code(&refused), Some(2));
}

#[test]
fn strict_coverage_reports_missing_failed_and_unreported_evidence() {
    let store = Store::new("evidence");
    store.record_with_completed("a", 1.0, true);
    store.record_with_completed("b", 2.0, false);
    store.record_ms("m", "c", 3.0);
    let args = ["--require-coverage", "prompt_ms", "--expect-group", "d"];
    let result = store.summary_of("prompt_ms", &args);
    assert_eq!(code(&result), Some(3), "{}", stderr(&result));
    assert_matches(&schema_document(), "summary", &stdout(&result));
    let selection = &json_of(&stdout(&result))["selection"];
    assert_eq!(selection["selected"], 3);
    let rows = &selection["coverage"];
    assert_eq!(rows[0]["completed"], 1);
    assert_eq!(rows[1]["failed"], 1);
    assert_eq!(rows[1]["usable"], 0);
    assert_eq!(rows[2]["unreported"], 1);
    assert_eq!(rows[3]["selected"], 0);
    for (group, name, exit) in [
        ("a", "prompt_ms", 0),
        ("a", "absent", 3),
        ("b", "prompt_ms", 3),
        ("d", "prompt_ms", 3),
    ] {
        let out = store.summary_of(name, &["--group", group, "--require-coverage", name]);
        assert_eq!(code(&out), Some(exit), "{}", stderr(&out));
        assert_eq!(json_of(&stdout(&out))["selection"]["met"], exit == 0);
    }
}

#[test]
fn selection_pins_the_filtered_batch_and_rejects_conflicts() {
    let store = Store::new("effective");
    for (group, batch) in [("a", "old"), ("b", "other"), ("a", "new"), ("b", "last-b")] {
        let run = format!(
            r#"{{"measurement":"m","group":"{group}","conditions":{{"batch":"{batch}"}},"observations":[{{"name":"x","kind":"flag","value":true}}]}}"#
        );
        assert!(store.run(&["record"], &run).status.success());
    }
    store.record_ms("m", "a", 1.0);
    let out = store.summary_of("x", &["--selection", "--batch", "last", "--group", "a"]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let selection = &json_of(&stdout(&out))["selection"];
    assert_eq!(selection["batch"], "new");
    assert_eq!(selection["selected"], 1);
    for args in [
        ["--condition", "batch=x", "--batch", "last"],
        ["--condition", "k=x", "--condition", "k=y"],
    ] {
        assert_eq!(code(&store.summary_of("x", &args)), Some(2));
    }
    for rest in [vec!["--b", "a"], vec!["--b", "b", "--group", "a"]] {
        let mut args = vec![
            "compare",
            "--measurement",
            "m",
            "--observation",
            "x",
            "--a",
            "a",
        ];
        args.extend(rest);
        assert_eq!(code(&store.run(&args, "")), Some(2));
    }
}

#[test]
fn summary_leaves_out_failed_runs_and_says_how_many() {
    let store = Store::new("summary-failed");
    store.record_with_completed("g", 1.0, true);
    store.record_with_completed("g", 3.0, true);
    store.record_with_completed("g", 900.0, false);
    let document = schema_document();

    let left_out = store.summary_of("prompt_ms", &[]);
    assert_matches(&document, "summary", &stdout(&left_out));
    let group = &json_of(&stdout(&left_out))["summaries"][0]["groups"][0];
    assert_eq!(
        (&group["runs"], &group["not_completed"]),
        (&3.into(), &1.into())
    );
    assert_eq!(group["number"]["count"], 2);
    assert_eq!(group["number"]["max"], 3.0);

    let all = store.summary_of("prompt_ms", &["--include-failed"]);
    assert_matches(&document, "summary", &stdout(&all));
    let group = &json_of(&stdout(&all))["summaries"][0]["groups"][0];
    assert_eq!(
        (&group["not_completed"], &group["number"]["count"]),
        (&0.into(), &3.into())
    );

    let passed = json_of(&stdout(&store.summary_of("completed", &[])));
    assert_eq!(passed["summaries"][0]["groups"][0]["flags"]["total"], 3);
    assert_eq!(passed["summaries"][0]["groups"][0]["not_completed"], 0);

    let text = store.run(
        &[
            "summary",
            "--measurement",
            "m",
            "--observation",
            "prompt_ms",
        ],
        "",
    );
    assert!(
        stdout(&text).starts_with("prompt_ms\n  g\truns=3\tnot_completed=1\tn=2\t"),
        "{}",
        stdout(&text)
    );
    let text = store.run(
        &[
            "summary",
            "--measurement",
            "m",
            "--observation",
            "prompt_ms",
            "--include-failed",
        ],
        "",
    );
    assert!(
        stdout(&text).starts_with("prompt_ms\n  g\truns=3\tn=3\t"),
        "{}",
        stdout(&text)
    );
}

#[test]
fn a_single_observation_scan_matches_the_full_report_with_failures() {
    let store = Store::new("scan-parity");
    store.record_with_completed("b", 7.0, true);
    store.record_with_completed("a", 9.0, false);
    store.record_with_completed("b", 3.0, true);
    store.record_with_completed("b", 20.0, false);
    for extra in [vec![], vec!["--include-failed"]] {
        let mut args = vec!["--json", "summary", "--measurement", "m"];
        args.extend_from_slice(&extra);
        let full = store.run(&args, "");
        assert_eq!(code(&full), Some(0), "{}", stderr(&full));
        let json = json_of(&stdout(&full));
        let all = json["summaries"].as_array().unwrap();
        assert_eq!(all.len(), 2);
        for expected in all {
            let name = expected["observation"].as_str().unwrap();
            let scanned = store.summary_of(name, &extra);
            assert_eq!(code(&scanned), Some(0), "{}", stderr(&scanned));
            let one = json_of(&stdout(&scanned));
            assert_eq!(&one["summaries"][0], expected);
        }
    }
}

#[test]
fn a_group_whose_every_run_failed_is_listed_and_not_compared() {
    let store = Store::new("summary-all-failed");
    store.record_with_completed("bad", 5.0, false);
    store.record_with_completed("good", 1.0, true);
    let document = schema_document();

    let summary = store.summary_of("prompt_ms", &[]);
    assert_matches(&document, "summary", &stdout(&summary));
    let groups = json_of(&stdout(&summary));
    assert_eq!(groups["summaries"][0]["groups"][0]["group"], "bad");
    assert_eq!(groups["summaries"][0]["groups"][0]["not_completed"], 1);
    assert_eq!(
        groups["summaries"][0]["groups"][0]["number"],
        serde_json::Value::Null
    );

    let compare = |extra: &[&str]| {
        let mut args = vec![
            "--json",
            "compare",
            "--measurement",
            "m",
            "--observation",
            "prompt_ms",
            "--a",
            "good",
            "--b",
            "bad",
        ];
        args.extend_from_slice(extra);
        store.run(&args, "")
    };
    let refused = compare(&[]);
    assert_eq!(code(&refused), Some(2));
    let error = json_of(&stderr(&refused));
    assert_eq!(error["error"]["code"], "no_figures");
    assert!(error["error"]["message"]
        .as_str()
        .unwrap()
        .contains("--include-failed"));

    let compared = compare(&["--include-failed"]);
    assert_eq!(code(&compared), Some(0), "{}", stderr(&compared));
    assert_matches(&document, "compare", &stdout(&compared));
    let compared = json_of(&stdout(&compared));
    assert_eq!(compared["a"]["not_completed"], 0);
    assert_eq!(compared["b"]["not_completed"], 0);
}

#[test]
fn summary_gives_the_error_and_the_signed_error_of_predictions() {
    let store = Store::new("predicted-summary");
    for measured in [101.0, 96.0, 100.0] {
        record_prediction(&store, "formula", 100.0, measured);
    }
    let text = store.run(
        &["summary", "--measurement", "fit", "--observation", "memory"],
        "",
    );
    assert_eq!(code(&text), Some(0), "{}", stderr(&text));
    assert!(
        stdout(&text).starts_with("memory\n  formula\truns=3\tn=3\terror_min=0\terror_median=1\terror_max=4\tsigned_error_min=-4\tsigned_error_median=0\tsigned_error_max=1\t% of predicted GB"),
        "{}",
        stdout(&text)
    );

    let json = read_predictions(&store, "summary", &[]);
    assert_eq!(code(&json), Some(0), "{}", stderr(&json));
    let document = json_of(&stdout(&store.run(&["schema"], "")));
    assert_matches(&document, "summary", &stdout(&json));
    assert_eq!(
        json_of(&stdout(&json))["summaries"][0]["groups"][0],
        serde_json::json!({
            "group": "formula", "runs": 3, "not_completed": 0, "number": null, "flags": null, "texts": null,
            "predicted": {
                "unit": "GB", "count": 3,
                "error": { "min": 0.0, "median": 1.0, "max": 4.0 },
                "signed_error": { "min": -4.0, "median": 0.0, "max": 1.0 },
            },
        })
    );
}

#[test]
fn a_prediction_of_zero_is_refused_with_its_own_code() {
    let store = Store::new("predicted-zero");
    record_prediction(&store, "g", 0.0, 1.0);
    let refused = read_predictions(&store, "summary", &[]);
    assert_eq!(code(&refused), Some(2), "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("zero_prediction"),
        "{}",
        stderr(&refused)
    );
    assert_eq!(stdout(&refused), "");
}

#[test]
fn summary_without_an_observation_summarises_each_one() {
    let store = store_of_two_measurements("summary-all");
    let all = store.run(&["--json", "summary", "--measurement", "m"], "");
    assert_eq!(code(&all), Some(0), "{}", stderr(&all));
    assert_matches(&schema_document(), "summary", &stdout(&all));
    let answer = json_of(&stdout(&all));
    assert_eq!(answer["measurement"], "m");
    let names: Vec<&str> = answer["summaries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["observation"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["prompt_ms", "completed"]);
    let text = stdout(&store.run(&["summary", "--measurement", "m"], ""));
    assert!(text.starts_with("prompt_ms\n  a\t"), "{text}");
    assert!(text.contains("\ncompleted\n  a\t"), "{text}");
}

#[test]
fn a_report_without_a_baseline_has_no_column_against_one() {
    let store = Store::new("report-no-baseline");
    store.record_ms("m", "g", 1.0);
    let markdown = stdout(&store.run(
        &[
            "report",
            "--measurement",
            "m",
            "--observation",
            "prompt_ms",
            "--markdown",
        ],
        "",
    ));
    assert_eq!(
        markdown,
        "| Group | n | Median | Range | Unit | Drift |\n|---|---|---|---|---|---|\n| g | 1 | 1 | 1–1 | ms |  |\n"
    );
    let text = stdout(&store.run(
        &["report", "--measurement", "m", "--observation", "prompt_ms"],
        "",
    ));
    assert_eq!(text, "g\tn=1\tmedian=1\trange=1–1\tms\n");
}

/// ADR yufv: drift is judged from eight numbers or more, and its size is given.
#[test]
fn a_report_flags_drift_from_eight_numbers_with_its_size() {
    let store = Store::new("report-drift");
    for value in [10.0, 10.0, 10.0, 10.0, 12.0, 12.0, 12.0, 12.0] {
        store.record_ms("m", "eight", value);
    }
    for value in [10.0, 10.0, 12.0, 12.0, 12.0] {
        store.record_ms("m", "five", value);
    }
    let json = store.run(
        &[
            "--json",
            "report",
            "--measurement",
            "m",
            "--observation",
            "prompt_ms",
        ],
        "",
    );
    assert_eq!(code(&json), Some(0), "{}", stderr(&json));
    assert_matches(&schema_document(), "report", &stdout(&json));
    let rows = json_of(&stdout(&json))["rows"].clone();
    let row = |group: &str| {
        rows.as_array()
            .unwrap()
            .iter()
            .find(|r| r["group"]["group"] == group)
            .unwrap()
            .clone()
    };
    assert_eq!(row("eight")["drifted"], true);
    assert_eq!(row("eight")["drift_percent"], 20.0);
    assert_eq!(
        row("five")["drifted"],
        serde_json::Value::Null,
        "too few to tell"
    );
    assert_eq!(row("five")["drift_percent"], serde_json::Value::Null);

    let text = store.run(
        &["report", "--measurement", "m", "--observation", "prompt_ms"],
        "",
    );
    assert!(
        stdout(&text).contains("\tdrifted +20%\n"),
        "{}",
        stdout(&text)
    );
    assert!(
        stderr(&text).contains("group 'eight' drifted, by +20%"),
        "{}",
        stderr(&text)
    );
    assert!(!stderr(&text).contains("'five'"), "{}", stderr(&text));
}

#[test]
fn report_compares_all_text_counts_and_shows_missing_values() {
    let store = Store::new("text-report");
    for group in ["base", "same", "other", "partial"] {
        record_outcome(&store, group, "a|b");
        record_outcome(
            &store,
            group,
            if group == "other" { "fault" } else { "a|b" },
        );
    }
    for group in ["partial", "absent"] {
        let run = format!(
            r#"{{"measurement":"probe","group":"{group}","observations":[{{"name":"different","kind":"text","value":"ok"}}]}}"#
        );
        let output = store.run(&["record"], &run);
        assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    }
    let mut args = vec![
        "report",
        "--measurement",
        "probe",
        "--observation",
        "outcome",
        "--baseline",
        "base",
    ];
    let output = store.run(&args, "");
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    for expected in [
        "base\tn=2\tmissing=0\tvalues=\"a|b\":2\tbaseline",
        "same\tn=2\tmissing=0\tvalues=\"a|b\":2\tsame counts",
        "other\tn=2\tmissing=0\tvalues=\"a|b\":1,\"fault\":1\tchanged counts",
        "partial\tn=2\tmissing=1\tvalues=\"a|b\":2\tincomplete",
        "absent\tn=0\tmissing=1\tvalues=-\tincomplete",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    args.push("--markdown");
    let md = store.run(&args, "");
    assert!(
        stdout(&md).contains(r#"| same | 2 | 0 | values="a\|b":2 | same counts |"#),
        "{}",
        stdout(&md)
    );
    args.pop();
    args.push("--json");
    let json = store.run(&args, "");
    assert_matches(&schema_document(), "report", &stdout(&json));
}

#[test]
fn summary_counts_the_values_of_a_text_observation_in_each_group() {
    let store = Store::new("text-summary");
    for outcome in ["fault", "exited", "fault"] {
        record_outcome(&store, "off", outcome);
    }
    for i in 0..12 {
        record_outcome(&store, "many", &format!("v{i:02}"));
    }

    let text = store.run(
        &[
            "summary",
            "--measurement",
            "probe",
            "--observation",
            "outcome",
        ],
        "",
    );
    assert_eq!(code(&text), Some(0), "{}", stderr(&text));
    let out = stdout(&text);
    assert!(
        out.contains("  off\truns=3\tvalues=\"fault\":2,\"exited\":1\n"),
        "{out}"
    );
    assert!(
        out.contains("\"v09\":1 +2 more\n"),
        "at most ten values: {out}"
    );

    let all = store.run(&["summary", "--measurement", "probe"], "");
    assert!(stdout(&all).starts_with("outcome\n"), "{}", stdout(&all));

    let json = store.run(
        &[
            "--json",
            "summary",
            "--measurement",
            "probe",
            "--observation",
            "outcome",
        ],
        "",
    );
    assert_eq!(code(&json), Some(0), "{}", stderr(&json));
    let document = json_of(&stdout(&store.run(&["schema"], "")));
    assert_matches(&document, "summary", &stdout(&json));
    let groups = &json_of(&stdout(&json))["summaries"][0]["groups"];
    let off = groups
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["group"] == "off")
        .unwrap();
    assert_eq!(
        off["texts"],
        serde_json::json!({ "total": 3, "values": [
            { "value": "fault", "count": 2 }, { "value": "exited", "count": 1 }
        ] })
    );
    let many = groups
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["group"] == "many")
        .unwrap();
    assert_eq!(
        many["texts"]["values"].as_array().unwrap().len(),
        12,
        "--json has every value"
    );

    let compared = store.run(
        &[
            "--json",
            "compare",
            "--measurement",
            "probe",
            "--observation",
            "outcome",
            "--a",
            "off",
            "--b",
            "many",
        ],
        "",
    );
    assert_eq!(code(&compared), Some(2));
    assert_eq!(json_of(&stderr(&compared))["error"]["code"], "not_numeric");
}

#[test]
fn summary_requiring_every_run_completed_exits_0_only_when_none_failed_and_prints_the_summary_either_way(
) {
    let store = Store::new("require-passed");
    store.record_with_completed("good", 1.0, true);
    store.record_with_completed("good", 2.0, true);
    store.record_with_completed("bad", 3.0, false);
    let document = schema_document();

    let met = store.run(
        &[
            "--json",
            "summary",
            "--measurement",
            "m",
            "--group",
            "good",
            "--require-completed",
        ],
        "",
    );
    assert_eq!(code(&met), Some(0), "{}", stderr(&met));
    assert_matches(&document, "summary", &stdout(&met));
    let answer: serde_json::Value = serde_json::from_slice(&met.stdout).unwrap();
    assert_eq!(
        answer["required"]["completed"],
        serde_json::json!({"met": true, "runs": 2, "failed": 0})
    );
    assert_eq!(answer["required"]["one_value"], serde_json::Value::Null);

    let unmet = store.run(
        &[
            "--json",
            "summary",
            "--measurement",
            "m",
            "--require-completed",
        ],
        "",
    );
    assert_eq!(code(&unmet), Some(3), "{unmet:?}");
    assert_matches(&document, "summary", &stdout(&unmet));
    let answer: serde_json::Value = serde_json::from_slice(&unmet.stdout).unwrap();
    assert_eq!(answer["required"]["completed"]["failed"], 1);
    assert_eq!(answer["required"]["completed"]["met"], false);
    let error: serde_json::Value =
        serde_json::from_slice(&unmet.stderr).expect("the error is JSON");
    assert_eq!(error["error"]["code"], "requirement_not_met");

    let text = store.run(
        &["summary", "--measurement", "m", "--require-completed"],
        "",
    );
    assert_eq!(code(&text), Some(3));
    assert!(
        stdout(&text).contains("prompt_ms"),
        "the summary is still printed: {}",
        stdout(&text)
    );
    assert!(
        stdout(&text).contains("required: every run completed: not met (1 of 3 runs failed)"),
        "{}",
        stdout(&text)
    );
}

#[test]
fn summary_requiring_one_value_exits_0_only_when_every_run_gave_the_same_value() {
    let store = Store::new("require-one-value");
    for outcome in ["same", "same"] {
        record_outcome(&store, "one", outcome);
    }
    record_outcome(&store, "two", "other");
    let document = schema_document();

    let met = store.run(
        &[
            "--json",
            "summary",
            "--measurement",
            "probe",
            "--group",
            "one",
            "--require-one-value",
            "outcome",
        ],
        "",
    );
    assert_eq!(code(&met), Some(0), "{}", stderr(&met));
    assert_matches(&document, "summary", &stdout(&met));
    let answer: serde_json::Value = serde_json::from_slice(&met.stdout).unwrap();
    assert_eq!(
        answer["required"]["one_value"],
        serde_json::json!({"observation": "outcome", "met": true, "runs": 2, "values": 1})
    );

    // Across every group read, not per group.
    let unmet = store.run(
        &[
            "summary",
            "--measurement",
            "probe",
            "--require-one-value",
            "outcome",
        ],
        "",
    );
    assert_eq!(code(&unmet), Some(3), "{unmet:?}");
    assert!(
        stdout(&unmet).contains("required: one value of outcome: not met (2 values in 3 runs)"),
        "{}",
        stdout(&unmet)
    );
}

#[test]
fn summary_requiring_one_value_of_an_observation_the_measurement_lacks_is_refused_by_its_code() {
    let store = Store::new("require-one-value-unknown");
    record_outcome(&store, "one", "same");
    let out = store.run(
        &[
            "--json",
            "summary",
            "--measurement",
            "probe",
            "--require-one-value",
            "digest",
        ],
        "",
    );
    assert_eq!(code(&out), Some(2), "{out:?}");
    let error: serde_json::Value = serde_json::from_slice(&out.stderr).expect("the error is JSON");
    assert_eq!(error["error"]["code"], "unknown_observation");
}

#[test]
fn summary_without_a_requirement_says_none_in_json() {
    let store = Store::new("require-nothing");
    store.record_with_completed("bad", 3.0, false);
    let out = store.run(&["--json", "summary", "--measurement", "m"], "");
    assert_eq!(
        code(&out),
        Some(0),
        "a failed run alone does not fail a summary"
    );
    let answer: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(answer["required"], serde_json::Value::Null);
}

fn summary_bounded(store: &Store, extra: &[&str], bound: &str) -> Output {
    let mut args = vec!["--json", "summary", "--measurement", "cold-load"];
    args.extend(extra);
    args.extend(["--require-median-at-most", bound]);
    store.run(&args, "")
}

#[test]
fn summary_requires_a_median_at_most_a_bound() {
    // Medians: fast 2, near 3.5, slow 11.
    let store = store_for_required("require-median");
    let document = schema_document();

    let met = summary_bounded(&store, &[], "prompt_ms=11");
    assert_eq!(code(&met), Some(0), "{}", stderr(&met));
    assert_matches(&document, "summary", &stdout(&met));
    let answer: serde_json::Value = serde_json::from_slice(&met.stdout).unwrap();
    assert_eq!(
        answer["required"]["median_at_most"],
        serde_json::json!({"observation": "prompt_ms", "bound": 11.0, "met": true, "groups": 3, "over": []})
    );

    let unmet = summary_bounded(&store, &[], "prompt_ms=10");
    assert_eq!(code(&unmet), Some(3), "{unmet:?}");
    assert_matches(&document, "summary", &stdout(&unmet));
    let answer: serde_json::Value = serde_json::from_slice(&unmet.stdout).unwrap();
    assert_eq!(
        answer["required"]["median_at_most"]["over"],
        serde_json::json!(["slow"])
    );
    let error: serde_json::Value = serde_json::from_slice(&unmet.stderr).unwrap();
    assert_eq!(error["error"]["code"], "requirement_not_met");

    // The filters choose the groups.
    let one = summary_bounded(&store, &["--group", "fast"], "prompt_ms=2");
    assert_eq!(code(&one), Some(0), "{}", stderr(&one));

    // A bound that is not OBSERVATION=NUMBER, or an observation the store lacks, is refused.
    for bound in ["prompt_ms", "prompt_ms=abc", "=3", "prompt_ms=inf"] {
        let out = summary_bounded(&store, &[], bound);
        assert_eq!(code(&out), Some(2), "{bound}: {out:?}");
    }
    let out = summary_bounded(&store, &[], "nothing=3");
    assert_eq!(code(&out), Some(2), "{out:?}");
}

#[test]
fn a_median_bound_on_a_memory_size_needs_its_unit() {
    // A figure in MiB: a bound of 19069665280 meant as bytes was always met.
    let store = Store::new("require-median-unit");
    let run = r#"{"measurement":"mem","group":"g","observations":[{"name":"peak","kind":"number","value":13699.0,"unit":"MiB","better":"lower"}]}"#;
    assert!(store.run(&["record"], run).status.success());
    let bounded = |bound: &str| {
        store.run(
            &[
                "--json",
                "summary",
                "--measurement",
                "mem",
                "--require-median-at-most",
                bound,
            ],
            "",
        )
    };
    let code_of = |out: &Output| json_of(&stderr(out))["error"]["code"].clone();

    let bare = bounded("peak=19069665280");
    assert_eq!(code(&bare), Some(2), "{bare:?}");
    assert_eq!(code_of(&bare), "unit_required");

    let met = bounded("peak=19069665280bytes");
    assert_eq!(code(&met), Some(0), "{}", stderr(&met));
    let answer: serde_json::Value = serde_json::from_slice(&met.stdout).unwrap();
    assert_eq!(answer["required"]["median_at_most"]["bound"], 18186.25);

    let unmet = bounded("peak=12GiB");
    assert_eq!(code(&unmet), Some(3), "{unmet:?}");
    assert_eq!(code(&bounded("peak=13700MiB")), Some(0));

    let wrong = bounded("peak=5ms");
    assert_eq!(code(&wrong), Some(2));
    assert_eq!(code_of(&wrong), "unit_mismatch");
}

#[test]
fn query_bounds_fail_loudly_with_actionable_hint_and_selection_reports_scan_stats() {
    let store = Store::new("bounds-and-diagnostics");
    for i in 0..12 {
        let group = format!("g{i}");
        let cond = format!("bucket={}", if i % 3 == 0 { "hot" } else { "cold" });
        let run = format!(
            r#"{{"measurement":"scale","group":"{group}","observations":[{{"name":"wall_time","kind":"number","value":{v},"unit":"ms","better":"lower"}},{{"name":"completed","kind":"flag","value":true}}]}}"#,
            v = i as f64 + 1.0
        );
        let rec = store.run(&["record", "--condition", &cond], &run);
        assert_eq!(code(&rec), Some(0), "{}", stderr(&rec));
    }

    // list --json surfaces scanned, matched, and truncated counts.
    let listed = store.run(
        &[
            "--json",
            "list",
            "--measurement",
            "scale",
            "--condition",
            "bucket=hot",
            "--limit",
            "2",
        ],
        "",
    );
    assert_eq!(code(&listed), Some(0), "{}", stderr(&listed));
    let listed_json = json_of(&stdout(&listed));
    assert_eq!(listed_json["truncated"], true);
    assert_eq!(listed_json["matched"], 2);
    assert!(listed_json["scanned"].as_u64().unwrap() > 2);

    // summary --selection reports scanned vs matched in both JSON and text output.
    let summary_json = store.run(
        &[
            "--json",
            "summary",
            "--measurement",
            "scale",
            "--condition",
            "bucket=hot",
            "--selection",
        ],
        "",
    );
    assert_eq!(code(&summary_json), Some(0), "{}", stderr(&summary_json));
    let sel = &json_of(&stdout(&summary_json))["selection"];
    assert_eq!(sel["scanned"], 4);
    assert_eq!(sel["matched"], 4);
    assert_eq!(sel["selected"], 4);
    assert_eq!(sel["truncated"], false);

    let summary_text = store.run(
        &[
            "summary",
            "--measurement",
            "scale",
            "--condition",
            "bucket=hot",
            "--selection",
        ],
        "",
    );
    assert_eq!(code(&summary_text), Some(0), "{}", stderr(&summary_text));
    assert!(
        stdout(&summary_text).contains("scanned=4 matched=4 selected=4 truncated=false"),
        "{}",
        stdout(&summary_text)
    );

    // report --selection also streams and surfaces scanned vs matched counts.
    let report_json = store.run(
        &[
            "--json",
            "report",
            "--measurement",
            "scale",
            "--observation",
            "wall_time",
            "--condition",
            "bucket=hot",
            "--selection",
        ],
        "",
    );
    assert_eq!(code(&report_json), Some(0), "{}", stderr(&report_json));
    let rsel = &json_of(&stdout(&report_json))["selection"];
    assert_eq!(rsel["scanned"], 4);
    assert_eq!(rsel["matched"], 4);
    assert_eq!(rsel["truncated"], false);

    // Exceeding --max-scan-rows fails with exit 2, code query_limit_exceeded, and an actionable hint.
    let row_bounded = store.run(
        &[
            "--json",
            "--max-scan-rows",
            "5",
            "summary",
            "--measurement",
            "scale",
        ],
        "",
    );
    assert_eq!(code(&row_bounded), Some(2), "{}", stdout(&row_bounded));
    let row_err = json_of(&stderr(&row_bounded));
    assert_eq!(row_err["error"]["code"], "query_limit_exceeded");
    assert!(
        row_err["error"]["recovery"]
            .as_str()
            .unwrap()
            .contains("--max-scan-rows"),
        "{row_err}"
    );

    // Exceeding --max-memory on high-cardinality overview/summary fails loudly with hint.
    let mem_bounded = store.run(
        &[
            "--json",
            "--max-memory",
            "256",
            "measurement",
            "list",
            "--measurement",
            "scale",
        ],
        "",
    );
    assert_eq!(code(&mem_bounded), Some(2), "{}", stdout(&mem_bounded));
    let mem_err = json_of(&stderr(&mem_bounded));
    assert_eq!(mem_err["error"]["code"], "query_limit_exceeded");
    assert!(
        mem_err["error"]["recovery"]
            .as_str()
            .unwrap()
            .contains("--max-memory"),
        "{mem_err}"
    );
}

#[test]
fn parse_bound_accepts_non_alphabetic_units_and_rejects_malformed_prefixes() {
    let store = Store::new("parse-bound-units");
    let run = r#"{
        "measurement": "rates",
        "group": "g",
        "observations": [
            {"name": "throughput", "kind": "number", "value": 12.0, "unit": "passes/hour", "better": "higher"},
            {"name": "speed", "kind": "number", "value": 45.0, "unit": "tok/s", "better": "higher"},
            {"name": "err_pct", "kind": "number", "value": 2.5, "unit": "%", "better": "lower"}
        ]
    }"#;
    assert_eq!(code(&store.run(&["record"], run)), Some(0));

    let pass = store.run(
        &[
            "summary",
            "--measurement",
            "rates",
            "--require-median-at-most",
            "throughput=15passes/hour",
            "--require-median-at-most",
            "speed=50tok/s",
            "--require-median-at-most",
            "err_pct=5%",
        ],
        "",
    );
    assert_eq!(code(&pass), Some(0), "{}", stderr(&pass));

    let fail = store.run(
        &[
            "summary",
            "--measurement",
            "rates",
            "--require-median-at-most",
            "err_pct=1.5%",
        ],
        "",
    );
    assert_eq!(code(&fail), Some(3), "{}", stderr(&fail));

    for bad in ["err_pct=1e", "err_pct=1E", "err_pct=1e+", "err_pct=1e-"] {
        let refused = store.run(
            &[
                "--json",
                "summary",
                "--measurement",
                "rates",
                "--require-median-at-most",
                bad,
            ],
            "",
        );
        assert_eq!(code(&refused), Some(2), "{bad}: {}", stderr(&refused));
        assert_eq!(
            json_of(&stderr(&refused))["error"]["code"],
            "usage",
            "{bad}"
        );
    }
}

#[test]
fn summary_supports_repeatable_group_and_repeatable_require_median_at_most() {
    let store = Store::new("summary-repeatable");
    let schema = schema_document();
    for (group, ms, mib) in [("a", 10.0, 512.0), ("b", 20.0, 1024.0), ("c", 90.0, 4096.0)] {
        let run = format!(
            r#"{{
                "measurement": "multi",
                "group": "{group}",
                "conditions": {{"batch": "20261230T100000-aaaa"}},
                "observations": [
                    {{"name": "walk_ms", "kind": "number", "value": {ms}, "unit": "ms", "better": "lower"}},
                    {{"name": "peak", "kind": "number", "value": {mib}, "unit": "MiB", "better": "lower"}}
                ]
            }}"#
        );
        assert_eq!(code(&store.run(&["record"], &run)), Some(0));
    }

    // Repeatable --group selects only a and b (including with --batch last) and passes both bounds.
    let ok_json = store.run(
        &[
            "--json",
            "summary",
            "--measurement",
            "multi",
            "--batch",
            "last",
            "--group",
            "a",
            "--group",
            "b",
            "--require-median-at-most",
            "walk_ms=25",
            "--require-median-at-most",
            "peak=2GiB",
        ],
        "",
    );
    assert_eq!(code(&ok_json), Some(0), "{}", stderr(&ok_json));
    assert_matches(&schema, "summary", &stdout(&ok_json));
    let doc = json_of(&stdout(&ok_json));
    let bounds = doc["required"]["median_at_most"].as_array().unwrap();
    assert_eq!(bounds.len(), 2, "{doc}");
    assert_eq!(bounds[0]["met"], true);
    assert_eq!(bounds[1]["met"], true);
    let groups: Vec<&str> = doc["summaries"][0]["groups"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|g| g["group"].as_str())
        .collect();
    assert_eq!(groups, vec!["a", "b"]);

    // When one of two repeated bounds fails, summary prints and exits 3.
    let fail_json = store.run(
        &[
            "--json",
            "summary",
            "--measurement",
            "multi",
            "--group",
            "a",
            "--group",
            "b",
            "--require-median-at-most",
            "walk_ms=25",
            "--require-median-at-most",
            "peak=700MiB",
        ],
        "",
    );
    assert_eq!(code(&fail_json), Some(3), "{}", stderr(&fail_json));
    assert_matches(&schema, "summary", &stdout(&fail_json));
    let fail_doc = json_of(&stdout(&fail_json));
    let fail_bounds = fail_doc["required"]["median_at_most"].as_array().unwrap();
    assert_eq!(fail_bounds[0]["met"], true);
    assert_eq!(fail_bounds[1]["met"], false);
    assert_eq!(fail_bounds[1]["over"], serde_json::json!(["b"]));

    // Single --require-median-at-most keeps the single-object JSON shape.
    let single_json = store.run(
        &[
            "--json",
            "summary",
            "--measurement",
            "multi",
            "--group",
            "a",
            "--require-median-at-most",
            "walk_ms=25",
        ],
        "",
    );
    assert_eq!(code(&single_json), Some(0), "{}", stderr(&single_json));
    assert_matches(&schema, "summary", &stdout(&single_json));
    assert!(json_of(&stdout(&single_json))["required"]["median_at_most"].is_object());
}

#[test]
fn numeric_report_markdown_escapes_pipe_and_backslash_in_cells() {
    let store = Store::new("markdown-escape");
    let run = r#"{
        "measurement": "esc",
        "group": "g1",
        "observations": [
            {"name": "rate", "kind": "number", "value": 10.0, "unit": "a|b\\c", "better": "higher"}
        ]
    }"#;
    assert_eq!(code(&store.run(&["record"], run)), Some(0));
    let report = store.run(
        &[
            "report",
            "--measurement",
            "esc",
            "--observation",
            "rate",
            "--markdown",
        ],
        "",
    );
    assert_eq!(code(&report), Some(0), "{}", stderr(&report));
    let md = stdout(&report);
    assert!(md.contains(r"a\|b\\c"), "{md}");
}

#[test]
fn report_refuses_markdown_with_json() {
    let store = Store::new("report-markdown-json-conflict");
    store.record_ms("m", "g", 1.0);
    for args in [
        &[
            "report",
            "--measurement",
            "m",
            "--observation",
            "prompt_ms",
            "--markdown",
            "--json",
        ][..],
        &[
            "--json",
            "report",
            "--measurement",
            "m",
            "--observation",
            "prompt_ms",
            "--markdown",
        ][..],
    ] {
        let refused = store.run(args, "");
        assert_eq!(code(&refused), Some(2), "{args:?}: {}", stderr(&refused));
        assert!(stdout(&refused).is_empty());
        let err = json_of(&stderr(&refused));
        assert_eq!(err["error"]["code"], "usage", "{args:?}: {err}");
        let msg = err["error"]["message"].as_str().unwrap_or_default();
        assert!(
            msg.contains("--markdown") && msg.contains("--json"),
            "{args:?}: {msg}"
        );
    }
}
