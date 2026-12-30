//! End-to-end tests for `compare`, requirements, tolerances, paired comparison, and text hygiene.

mod common;

use std::process::Output;

use common::*;

#[test]
fn compare_separated_groups_says_which_is_better() {
    let store = Store::new("compare-apart");
    for value in [1.0, 2.0, 3.0] {
        store.record_ms("cold-load", "fast", value);
    }
    for value in [10.0, 11.0, 12.0] {
        store.record_ms("cold-load", "slow", value);
    }
    let compared = store.run(
        &[
            "compare",
            "--measurement",
            "cold-load",
            "--observation",
            "prompt_ms",
            "--a",
            "fast",
            "--b",
            "slow",
        ],
        "",
    );
    let text = stdout(&compared);
    assert_eq!(code(&compared), Some(0));
    assert!(text.contains("difference of medians (b - a): 9"), "{text}");
    assert!(
        text.contains(
            "verdict: fast is better, and p is above the limit, but the ranges do not overlap"
        ),
        "{text}"
    );
}

#[test]
fn compare_groups_whose_ranges_overlap_but_whose_ranks_are_shifted_name_the_better_one() {
    let store = Store::new("compare-shifted");
    for n in 0..20 {
        store.record_ms("cold-load", "base", 100.0 + n as f64);
        store.record_ms("cold-load", "gain", 95.0 + n as f64);
    }
    let compared = store.run(
        &[
            "--json",
            "compare",
            "--measurement",
            "cold-load",
            "--observation",
            "prompt_ms",
            "--a",
            "base",
            "--b",
            "gain",
        ],
        "",
    );
    assert_eq!(code(&compared), Some(0));
    let value = json_of(&stdout(&compared));
    assert_eq!(value["within_spread"], false, "{value}");
    assert_eq!(value["better"], "gain");
    let p = value["p_value"].as_f64().unwrap();
    assert!(p > 0.001 && p <= 0.05, "{p}");
}

#[test]
fn compare_overlapping_groups_is_within_the_noise() {
    let store = Store::new("compare-overlap");
    for value in [1.0, 2.0, 3.0] {
        store.record_ms("cold-load", "a", value);
    }
    for value in [2.5, 3.5, 4.5] {
        store.record_ms("cold-load", "b", value);
    }
    let compared = store.run(
        &[
            "compare",
            "--measurement",
            "cold-load",
            "--observation",
            "prompt_ms",
            "--a",
            "a",
            "--b",
            "b",
        ],
        "",
    );
    assert!(
        stdout(&compared).contains("within the noise"),
        "{}",
        stdout(&compared)
    );
}

#[test]
fn compare_names_a_missing_group() {
    let store = Store::new("compare-missing");
    store.record_ms("cold-load", "a", 1.0);
    let refused = store.run(
        &[
            "compare",
            "--measurement",
            "cold-load",
            "--observation",
            "prompt_ms",
            "--a",
            "a",
            "--b",
            "nope",
        ],
        "",
    );
    assert_eq!(code(&refused), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("no group named 'nope'"));
}

#[test]
fn compare_refuses_groups_with_different_units() {
    let store = Store::new("compare-units");
    store.record_ms("m", "ms-group", 1.0);
    let seconds = r#"{"measurement":"m","group":"s-group","observations":[{"name":"prompt_ms","kind":"number","value":1,"unit":"s","better":"lower"}]}"#;
    assert!(store.run(&["record"], seconds).status.success());
    let refused = store.run(
        &[
            "compare",
            "--measurement",
            "m",
            "--observation",
            "prompt_ms",
            "--a",
            "ms-group",
            "--b",
            "s-group",
            "--json",
        ],
        "",
    );
    assert_eq!(code(&refused), Some(2));
    assert_eq!(json_of(&stderr(&refused))["error"]["code"], "mixed_units");
}

/// Two groups of flags are compared by their counts, with Fisher's exact test (ADR dz8c).
#[test]
fn compare_of_flags_gives_the_counts_the_rates_and_the_p_value() {
    let store = Store::new("compare-flags");
    for _ in 0..10 {
        store.record_flag("a", true);
    }
    for i in 0..10 {
        store.record_flag("b", i < 2);
    }
    for i in 0..3 {
        store.record_flag("c", i < 2);
    }
    let document = schema_document();
    let compare = |a: &str, b: &str, json: bool| {
        let mut args = vec![];
        if json {
            args.push("--json");
        }
        args.extend([
            "compare",
            "--measurement",
            "m",
            "--observation",
            "ok",
            "--a",
            a,
            "--b",
            b,
        ]);
        store.run(&args, "")
    };
    let text = compare("a", "b", false);
    assert_eq!(code(&text), Some(0), "{}", stderr(&text));
    let shown = stdout(&text);
    assert!(
        shown.contains("true=10/10") && shown.contains("true=2/10"),
        "{shown}"
    );
    assert!(shown.contains("share of true: a 100%, b 20%"), "{shown}");
    assert!(
        shown.contains("difference of shares (b - a): -80 percentage points"),
        "{shown}"
    );
    assert!(
        shown.contains("95% Newcombe interval (b - a): [-94.332 to -38.404] percentage points"),
        "{shown}"
    );
    assert!(
        shown.contains("p (Fisher's exact test, two-sided"),
        "{shown}"
    );
    assert!(
        shown.contains("verdict: a has the larger share of true"),
        "{shown}"
    );

    let json = compare("a", "b", true);
    assert_eq!(code(&json), Some(0), "{}", stderr(&json));
    assert_matches(&document, "compare", &stdout(&json));
    let value: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(value["kind"], "flag");
    assert_eq!(value["a"]["flags"]["completed"], 10);
    assert_eq!(value["b"]["flags"]["total"], 10);
    assert_eq!(value["rate_a"], 100.0);
    assert_eq!(value["rate_b"], 20.0);
    assert_eq!(value["difference"], -80.0);
    let p = value["p_value"].as_f64().unwrap();
    assert!(p > 0.0 && p < 0.001, "{p}");
    assert_eq!(value["larger"], "a");
    assert!(value["within_spread"].is_null() && value["better"].is_null());

    let close = compare("a", "c", true);
    assert_matches(&document, "compare", &stdout(&close));
    let value: serde_json::Value = serde_json::from_str(&stdout(&close)).unwrap();
    assert!(value["p_value"].as_f64().unwrap() > 0.05);
    assert!(value["larger"].is_null(), "within the noise");
    assert!(
        stdout(&compare("a", "c", false)).contains("verdict: within the noise: p is above 0.05")
    );
}

/// A flag is not compared with a number, and text is not compared at all (ADR dz8c).
#[test]
fn compare_refuses_a_flag_against_a_number_and_any_text() {
    let store = Store::new("compare-kinds");
    store.record_flag("flags", true);
    store.record_observation(
        "numbers",
        r#"{"name":"ok","kind":"number","value":1,"unit":"ms","better":"lower"}"#,
    );
    store.record_observation("notes", r#"{"name":"note","kind":"text","value":"hi"}"#);
    store.record_observation("notes2", r#"{"name":"note","kind":"text","value":"ho"}"#);
    let refused = |observation: &str, a: &str, b: &str| {
        let output = store.run(
            &[
                "--json",
                "compare",
                "--measurement",
                "m",
                "--observation",
                observation,
                "--a",
                a,
                "--b",
                b,
            ],
            "",
        );
        assert_eq!(code(&output), Some(2), "{}", stderr(&output));
        json_of(&stderr(&output))["error"]["code"].clone()
    };
    assert_eq!(refused("ok", "flags", "numbers"), "mixed_kinds");
    assert_eq!(refused("note", "notes", "notes2"), "not_numeric");
}

#[test]
fn compare_refuses_groups_so_far_apart_that_the_difference_is_not_a_number() {
    let store = Store::new("out-of-range");
    store.record_ms("m", "low", -1.7e308);
    store.record_ms("m", "high", 1.7e308);
    let output = store.run(
        &[
            "--json",
            "compare",
            "--measurement",
            "m",
            "--observation",
            "prompt_ms",
            "--a",
            "low",
            "--b",
            "high",
        ],
        "",
    );
    assert_eq!(code(&output), Some(2), "{}", stdout(&output));
    assert!(
        stderr(&output).contains("out_of_range"),
        "{}",
        stderr(&output)
    );
    assert_eq!(stdout(&output), "", "nothing is printed as a result");
}

#[test]
fn compare_names_the_group_with_the_lower_error_and_gives_the_signed_difference() {
    let store = Store::new("predicted-compare");
    for measured in [80.0, 82.0] {
        record_prediction(&store, "old", 100.0, measured);
    }
    for measured in [101.0, 102.0] {
        record_prediction(&store, "new", 100.0, measured);
    }
    let output = read_predictions(&store, "compare", &["--a", "old", "--b", "new"]);
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    let document = json_of(&stdout(&store.run(&["schema"], "")));
    assert_matches(&document, "compare", &stdout(&output));
    let compared = json_of(&stdout(&output));
    assert_eq!(compared["better"], "new");
    assert_eq!(compared["within_spread"], false);
    assert_eq!(compared["difference"], -17.5);
    assert_eq!(compared["signed_difference"], 20.5);
    let text = store.run(
        &[
            "compare",
            "--measurement",
            "fit",
            "--observation",
            "memory",
            "--a",
            "old",
            "--b",
            "new",
        ],
        "",
    );
    assert!(
        stdout(&text).contains("difference of signed error medians (b - a): 20.5"),
        "{}",
        stdout(&text)
    );
}

#[test]
fn predictions_are_not_compared_with_numbers() {
    let store = Store::new("predicted-mixed");
    record_prediction(&store, "predicted", 100.0, 101.0);
    let number = r#"{"measurement":"fit","group":"number","observations":[{"name":"memory","kind":"number","value":1,"unit":"GB","better":"lower"}]}"#;
    assert!(store.run(&["record"], number).status.success());
    let refused = read_predictions(&store, "compare", &["--a", "predicted", "--b", "number"]);
    assert_eq!(code(&refused), Some(2), "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("mixed_kinds"),
        "{}",
        stderr(&refused)
    );
}

// ---------------------------------------------------------------------------------------------
// `compare --require-better`: the verdict as an exit code (ADR j3at)

fn compare_requiring(store: &Store, a: &str, b: &str, required: &str, json: bool) -> Output {
    let mut args = vec![];
    if json {
        args.push("--json");
    }
    args.extend([
        "compare",
        "--measurement",
        "cold-load",
        "--observation",
        "prompt_ms",
        "--a",
        a,
        "--b",
        b,
        "--require-better",
        required,
    ]);
    store.run(&args, "")
}

fn compare_not_worse(store: &Store, a: &str, b: &str, required: &str, json: bool) -> Output {
    let mut args = vec![];
    if json {
        args.push("--json");
    }
    args.extend([
        "compare",
        "--measurement",
        "cold-load",
        "--observation",
        "prompt_ms",
        "--a",
        a,
        "--b",
        b,
        "--require-not-worse",
        required,
    ]);
    store.run(&args, "")
}

#[test]
fn a_group_that_is_better_or_within_the_noise_is_not_worse_and_only_a_worse_one_exits_3() {
    let store = store_for_required("require-not-worse");
    // Better, in either position.
    for (a, b) in [("fast", "slow"), ("slow", "fast")] {
        let out = compare_not_worse(&store, a, b, "fast", false);
        assert_eq!(code(&out), Some(0), "{out:?}");
        assert!(stdout(&out).contains("required: fast is not worse: met"));
    }
    // Within the noise is not worse.
    let out = compare_not_worse(&store, "fast", "near", "near", false);
    assert_eq!(code(&out), Some(0), "{out:?}");
    // The other side better: the comparison is printed, then exit 3 with the verdict's code.
    let out = compare_not_worse(&store, "fast", "slow", "slow", true);
    assert_eq!(code(&out), Some(3), "{out:?}");
    let answer: serde_json::Value = serde_json::from_slice(&out.stdout).expect("JSON");
    assert_eq!(answer["required"]["rule"], "not_worse");
    assert_eq!(answer["required"]["met"], false);
    let error: serde_json::Value = serde_json::from_slice(&out.stderr).expect("JSON");
    assert_eq!(error["error"]["code"], "verdict_not_met");
    // The rule is `better` for --require-better.
    let out = compare_requiring(&store, "fast", "slow", "fast", true);
    let answer: serde_json::Value = serde_json::from_slice(&out.stdout).expect("JSON");
    assert_eq!(answer["required"]["rule"], "better");
}

#[test]
fn the_two_requirements_together_or_a_group_that_is_not_compared_are_usage_errors() {
    let store = store_for_required("require-not-worse-usage");
    let out = store.run(
        &[
            "compare",
            "--measurement",
            "cold-load",
            "--observation",
            "prompt_ms",
            "--a",
            "fast",
            "--b",
            "slow",
            "--require-better",
            "fast",
            "--require-not-worse",
            "fast",
        ],
        "",
    );
    assert_eq!(code(&out), Some(2), "{out:?}");
    let out = compare_not_worse(&store, "fast", "slow", "other", false);
    assert_eq!(code(&out), Some(2), "{out:?}");
}

#[test]
fn a_required_verdict_that_holds_exits_0_and_says_so() {
    let store = store_for_required("require-met");
    for (a, b) in [("fast", "slow"), ("slow", "fast")] {
        let out = compare_requiring(&store, a, b, "fast", false);
        let text = stdout(&out);
        assert_eq!(code(&out), Some(0), "{out:?}");
        assert!(text.contains("required: fast is better: met"), "{text}");
    }
}

#[test]
fn a_required_verdict_that_fails_prints_the_comparison_then_exits_3_with_its_code() {
    let store = store_for_required("require-unmet");
    // The other group is the better one.
    let out = compare_requiring(&store, "fast", "slow", "slow", false);
    assert_eq!(code(&out), Some(3), "{out:?}");
    let text = stdout(&out);
    assert!(
        text.contains("verdict: fast is better"),
        "the comparison is still printed: {text}"
    );
    assert!(text.contains("required: slow is better: not met"), "{text}");
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("ledgerbook: "));

    // Within the noise is not better.
    let out = compare_requiring(&store, "fast", "near", "fast", false);
    assert_eq!(code(&out), Some(3), "{out:?}");

    // With --json the answer is on standard output and the error, with its code, on standard error.
    let out = compare_requiring(&store, "fast", "slow", "slow", true);
    assert_eq!(code(&out), Some(3));
    let answer: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("the answer is JSON");
    assert_eq!(answer["required"]["group"], "slow");
    assert_eq!(answer["required"]["met"], false);
    let error: serde_json::Value = serde_json::from_slice(&out.stderr).expect("the error is JSON");
    assert_eq!(error["error"]["code"], "verdict_not_met");
}

#[test]
fn a_required_group_that_is_neither_a_nor_b_is_a_usage_error_and_nothing_is_judged() {
    let store = store_for_required("require-usage");
    let out = compare_requiring(&store, "fast", "slow", "near", false);
    assert_eq!(code(&out), Some(2), "{out:?}");
    assert!(
        stdout(&out).is_empty(),
        "no comparison for a request that is wrong"
    );
}

#[test]
fn compare_without_a_requirement_says_none_in_json_and_exits_0_whatever_the_verdict() {
    let store = store_for_required("require-none");
    let out = store.run(
        &[
            "--json",
            "compare",
            "--measurement",
            "cold-load",
            "--observation",
            "prompt_ms",
            "--a",
            "fast",
            "--b",
            "near",
        ],
        "",
    );
    assert_eq!(code(&out), Some(0));
    let answer: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(answer["required"].is_null(), "{answer}");
}

#[test]
fn for_flags_the_group_with_the_larger_share_of_true_is_the_better_one() {
    let store = Store::new("require-flags");
    for _ in 0..10 {
        store.record_flag("always", true);
    }
    for i in 0..10 {
        store.record_flag("rarely", i < 2);
    }
    let compare = |required: &str| {
        store.run(
            &[
                "compare",
                "--measurement",
                "m",
                "--observation",
                "ok",
                "--a",
                "always",
                "--b",
                "rarely",
                "--require-better",
                required,
            ],
            "",
        )
    };
    assert_eq!(code(&compare("always")), Some(0));
    assert_eq!(code(&compare("rarely")), Some(3));
}

#[test]
fn explained_verdict_separates_evidence_and_acceptance() {
    let store = Store::new("evidence-verdict");
    for (group, value) in [("a", 2.0), ("b", 3.0), ("c", 2.0), ("zero", 0.0)] {
        store.record_ms("m", group, value);
    }
    for (group, tolerance, exit, reason) in [
        ("b", "50", 0, "within_tolerance"),
        ("b", "49", 3, "requirement_failed"),
        ("c", "1", 0, "no_opposing_winner"),
    ] {
        let out = store.run(
            &[
                "--json",
                "compare",
                "--selection",
                "--measurement",
                "m",
                "--observation",
                "prompt_ms",
                "--a",
                "a",
                "--b",
                group,
                "--require-not-worse",
                group,
                "--tolerance",
                tolerance,
            ],
            "",
        );
        assert_eq!(code(&out), Some(exit), "{}", stderr(&out));
        assert_matches(&schema_document(), "compare", &stdout(&out));
        let decision = &json_of(&stdout(&out))["selection"]["decisions"][0];
        assert_eq!(decision["acceptance"], reason);
        assert_eq!(decision["n_a"], 1);
        assert_eq!(
            decision["reason"],
            if group == "b" {
                "disjoint_ranges"
            } else {
                "tied_effect"
            }
        );
    }
    for (group, value) in [("low", 1), ("high", 20)] {
        let run = format!(
            r#"{{"measurement":"m","group":"{group}","observations":[{{"name":"size","kind":"number","value":{value},"unit":"items","better":"none"}}]}}"#
        );
        assert!(store.run(&["record"], &run).status.success());
    }
    let no_preference = store.run(
        &[
            "--json",
            "compare",
            "--selection",
            "--measurement",
            "m",
            "--observation",
            "size",
            "--a",
            "low",
            "--b",
            "high",
        ],
        "",
    );
    assert_eq!(
        json_of(&stdout(&no_preference))["selection"]["decisions"][0]["reason"],
        "no_preference"
    );
    let report = store.run(
        &[
            "--json",
            "report",
            "--measurement",
            "m",
            "--observation",
            "prompt_ms",
            "--baseline",
            "zero",
            "--selection",
        ],
        "",
    );
    assert_matches(&schema_document(), "report", &stdout(&report));
    assert_eq!(
        json_of(&stdout(&report))["selection"]["decisions"][0]["effect"],
        2.0
    );
}

#[test]
fn compare_allows_a_tolerance_with_require_not_worse() {
    // slow (median 11) is worse than fast (median 2) by 450 % of fast's median.
    let store = store_for_required("require-tolerance");
    let document = schema_document();
    let tolerant = |percent: &str| {
        let mut args = vec!["--json"];
        args.extend([
            "compare",
            "--measurement",
            "cold-load",
            "--observation",
            "prompt_ms",
            "--a",
            "fast",
            "--b",
            "slow",
            "--require-not-worse",
            "slow",
            "--tolerance",
            percent,
        ]);
        store.run(&args, "")
    };

    let within = tolerant("460");
    assert_eq!(code(&within), Some(0), "{}", stderr(&within));
    assert_matches(&document, "compare", &stdout(&within));
    let answer: serde_json::Value = serde_json::from_slice(&within.stdout).unwrap();
    assert_eq!(answer["required"]["tolerance_percent"], 460.0);
    assert_eq!(answer["required"]["met"], true);

    let beyond = tolerant("440");
    assert_eq!(code(&beyond), Some(3), "{beyond:?}");
    assert_matches(&document, "compare", &stdout(&beyond));
    let error: serde_json::Value = serde_json::from_slice(&beyond.stderr).unwrap();
    assert_eq!(error["error"]["code"], "verdict_not_met");

    // Without a tolerance the field is null.
    let plain = compare_not_worse(&store, "fast", "near", "near", true);
    let answer: serde_json::Value = serde_json::from_slice(&plain.stdout).unwrap();
    assert!(answer["required"]["tolerance_percent"].is_null());

    // Not above 0, or without --require-not-worse: usage errors.
    for percent in ["0", "-5", "abc"] {
        let out = tolerant(percent);
        assert_eq!(code(&out), Some(2), "{percent}: {out:?}");
    }
    let out = store.run(
        &[
            "compare",
            "--measurement",
            "cold-load",
            "--observation",
            "prompt_ms",
            "--a",
            "fast",
            "--b",
            "slow",
            "--tolerance",
            "10",
        ],
        "",
    );
    assert_eq!(code(&out), Some(2), "{out:?}");
}

// `compare --pair-by KEY`: the runs of each session are paired, and the differences tested (ADR 3e7w)

/// Seven sessions, each with `fast` (1 ms more than the session's base) and `slow` (10 ms more).
fn store_paired(name: &str) -> Store {
    let store = Store::new(name);
    for session in 1..=7 {
        let base = f64::from(session);
        for (group, value) in [("fast", base + 1.0), ("slow", base + 10.0)] {
            let run = format!(
                r#"{{"measurement":"cold-load","group":"{group}","observations":[{{"name":"prompt_ms","kind":"number","value":{value},"unit":"ms","better":"lower"}}]}}"#
            );
            let recorded = store.run(
                &["record", "--condition", &format!("session=s{session}")],
                &run,
            );
            assert_eq!(code(&recorded), Some(0), "{}", stderr(&recorded));
        }
    }
    store
}

fn compare_paired_with(store: &Store, required: &[&str], json: bool) -> Output {
    let mut args = vec![];
    if json {
        args.push("--json");
    }
    args.extend([
        "compare",
        "--measurement",
        "cold-load",
        "--observation",
        "prompt_ms",
        "--a",
        "fast",
        "--b",
        "slow",
        "--pair-by",
        "session",
    ]);
    args.extend_from_slice(required);
    store.run(&args, "")
}

#[test]
fn compare_paired_tests_the_differences_of_the_pairs_and_names_the_better_group() {
    let store = store_paired("pair-better");
    let compared = compare_paired_with(&store, &[], false);
    let text = stdout(&compared);
    assert_eq!(code(&compared), Some(0), "{text}");
    assert!(text.contains("paired by session: 7 pairs"), "{text}");
    assert!(
        text.contains("median of paired differences (b - a): 9 ms"),
        "{text}"
    );
    assert!(text.contains("7 differing, 0 tied"), "{text}");
    assert!(text.contains("verdict: fast is better"), "{text}");
}

#[test]
fn compare_paired_requirement_is_an_exit_code() {
    let store = store_paired("pair-required");
    let met = compare_paired_with(&store, &["--require-better", "fast"], false);
    assert_eq!(code(&met), Some(0), "{}", stdout(&met));
    let unmet = compare_paired_with(&store, &["--require-better", "slow"], false);
    assert_eq!(code(&unmet), Some(3), "{}", stdout(&unmet));
}

#[test]
fn paired_metadata_only_comes_from_eligible_rows() {
    let store = Store::new("pair-scope");
    for (group, better, completed) in [
        ("other", "higher", true),
        ("fast", "higher", false),
        ("slow", "lower", true),
        ("fast", "lower", true),
    ] {
        for i in 1..=6 {
            let value = if group == "slow" { 2 } else { 1 };
            let run = format!(
                r#"{{"measurement":"cold-load","group":"{group}","observations":[{{"name":"prompt_ms","kind":"number","value":{value},"unit":"ms","better":"{better}"}},{{"name":"completed","kind":"flag","value":{completed}}}]}}"#
            );
            let result = store.run(&["record", "--condition", &format!("session={i}")], &run);
            assert_eq!(code(&result), Some(0), "{}", stderr(&result));
        }
    }
    let compared = compare_paired_with(&store, &[], true);
    assert_eq!(json_of(&stdout(&compared))["better"], "fast");
    let detailed = compare_paired_with(&store, &["--pair-coverage"], true);
    let json = json_of(&stdout(&detailed));
    assert_eq!(json["coverage"]["a"]["failed"], 6);
    assert_eq!(json["coverage"]["b"]["failed"], 0);
    assert_eq!(json["coverage"]["unit"], "ms");
    assert_eq!(json["coverage"]["differing"], 6);
    assert_eq!(json["coverage"]["tied"], 0);
    let mixed = compare_paired_with(&store, &["--include-failed"], true);
    assert_eq!(code(&mixed), Some(2), "{}", stdout(&mixed));
}

#[test]
fn compare_paired_json_has_the_schema_shape() {
    let store = store_paired("pair-json");
    let compared = compare_paired_with(&store, &["--require-better", "fast"], true);
    let json: serde_json::Value = serde_json::from_str(&stdout(&compared)).expect("json");
    assert_eq!(json["paired_by"], "session", "{json}");
    assert_eq!(json["pairs"], 7, "{json}");
    assert_eq!(json["better"], "fast", "{json}");
    assert_eq!(json["within_noise"], false, "{json}");
    assert_eq!(json["required"]["met"], true, "{json}");
}

#[test]
fn compare_paired_refuses_flags_and_groups_with_no_shared_pair() {
    let store = store_paired("pair-refused");
    // No session holds both groups: nothing to pair.
    let unpaired = store.run(
        &[
            "--json",
            "compare",
            "--measurement",
            "cold-load",
            "--observation",
            "prompt_ms",
            "--a",
            "fast",
            "--b",
            "absent",
            "--pair-by",
            "session",
        ],
        "",
    );
    assert_eq!(code(&unpaired), Some(2), "{}", stdout(&unpaired));
    let unpaired_err = json_of(&stderr(&unpaired));
    assert_eq!(unpaired_err["error"]["code"], "no_such_group");
    assert_eq!(
        unpaired_err["error"]["known"],
        serde_json::json!(["fast", "slow"])
    );
    assert!(
        unpaired_err["error"]["recovery"]
            .as_str()
            .unwrap()
            .contains("list"),
        "{unpaired_err}"
    );
    // An observation that does not exist on the measurement is refused with its known list.
    let flag = store.run(
        &[
            "--json",
            "compare",
            "--measurement",
            "cold-load",
            "--observation",
            "completed",
            "--a",
            "fast",
            "--b",
            "slow",
            "--pair-by",
            "session",
        ],
        "",
    );
    assert_eq!(code(&flag), Some(2), "{}", stdout(&flag));
    let flag_err = json_of(&stderr(&flag));
    assert_eq!(flag_err["error"]["code"], "unknown_observation");
    assert_eq!(flag_err["error"]["known"], serde_json::json!(["prompt_ms"]));
}

#[test]
fn compare_paired_refuses_fewer_than_six_differing_pairs() {
    let store = Store::new("pair-few");
    for session in 1..=5 {
        for (group, value) in [
            ("fast", f64::from(session)),
            ("slow", f64::from(session) + 10.0),
        ] {
            let run = format!(
                r#"{{"measurement":"cold-load","group":"{group}","observations":[{{"name":"prompt_ms","kind":"number","value":{value},"unit":"ms","better":"lower"}}]}}"#
            );
            let recorded = store.run(
                &["record", "--condition", &format!("session=s{session}")],
                &run,
            );
            assert_eq!(code(&recorded), Some(0), "{}", stderr(&recorded));
        }
    }
    // Every pair differs in the same direction, yet five pairs cannot be significant.
    let refused = store.run(
        &[
            "--json",
            "compare",
            "--measurement",
            "cold-load",
            "--observation",
            "prompt_ms",
            "--a",
            "fast",
            "--b",
            "slow",
            "--pair-by",
            "session",
            "--require-better",
            "fast",
        ],
        "",
    );
    assert_eq!(code(&refused), Some(2), "{}", stdout(&refused));
    let refused_err = json_of(&stderr(&refused));
    assert_eq!(refused_err["error"]["code"], "too_few_pairs");
    assert!(
        refused_err["error"]["recovery"]
            .as_str()
            .unwrap()
            .contains("--pair-by"),
        "{refused_err}"
    );
}

#[test]
fn compare_help_omits_group_and_cli_rejects_it() {
    let store = Store::new("compare-no-group");
    let help = store.run(&["compare", "--help"], "");
    assert_eq!(code(&help), Some(0), "{}", stderr(&help));
    let help_text = stdout(&help);
    assert!(!help_text.contains("--group"), "{help_text}");

    let rejected = store.run(
        &[
            "--json",
            "compare",
            "--measurement",
            "m",
            "--observation",
            "prompt_ms",
            "--a",
            "a",
            "--b",
            "b",
            "--group",
            "a",
        ],
        "",
    );
    assert_eq!(code(&rejected), Some(2), "{}", stderr(&rejected));
    assert_eq!(json_of(&stderr(&rejected))["error"]["code"], "usage");
}

#[test]
fn human_text_outputs_avoid_raw_debug_and_json_and_use_accurate_labels() {
    let store = Store::new("text-hygiene");
    for (group, ms, ok) in [
        ("a", 1.0, true),
        ("a", 10.0, true),
        ("a", 10.0, true),
        ("a", 10.0, true),
        ("a", 10.0, true),
        ("b", 10.0, false),
        ("b", 10.0, false),
        ("b", 10.0, false),
        ("b", 10.0, false),
        ("b", 100.0, false),
    ] {
        let run = format!(
            r#"{{
                "measurement": "hyg",
                "group": "{group}",
                "observations": [
                    {{"name": "completed", "kind": "flag", "value": true}},
                    {{"name": "ok", "kind": "flag", "value": {ok}}},
                    {{"name": "lat", "kind": "number", "value": {ms}, "unit": "ms", "better": "lower"}}
                ]
            }}"#
        );
        assert_eq!(code(&store.run(&["record"], &run)), Some(0));
    }

    // 1. Flag labels: completed uses completed=X/Y, non-completed flag uses true=X/Y.
    let cmp_completed = store.run(
        &[
            "compare",
            "--measurement",
            "hyg",
            "--observation",
            "completed",
            "--a",
            "a",
            "--b",
            "b",
        ],
        "",
    );
    assert_eq!(code(&cmp_completed), Some(0), "{}", stderr(&cmp_completed));
    assert!(stdout(&cmp_completed).contains("completed=5/5"));

    let cmp_ok = store.run(
        &[
            "compare",
            "--measurement",
            "hyg",
            "--observation",
            "ok",
            "--a",
            "a",
            "--b",
            "b",
        ],
        "",
    );
    assert_eq!(code(&cmp_ok), Some(0), "{}", stderr(&cmp_ok));
    let ok_text = stdout(&cmp_ok);
    assert!(
        ok_text.contains("true=5/5") && ok_text.contains("true=0/5"),
        "{ok_text}"
    );
    assert!(!ok_text.contains("completed="), "{ok_text}");

    // 2. Tied medians with direction set say medians are tied (not "no direction").
    let cmp_tied = store.run(
        &[
            "compare",
            "--measurement",
            "hyg",
            "--observation",
            "lat",
            "--a",
            "a",
            "--b",
            "b",
        ],
        "",
    );
    assert_eq!(code(&cmp_tied), Some(0), "{}", stderr(&cmp_tied));
    let tied_text = stdout(&cmp_tied);
    assert!(!tied_text.contains("no direction"), "{tied_text}");

    // 3. Selection + verdict text have no raw Debug formatting (`Some(`, `n=(`, `{"`, `[]`).
    let sel = store.run(
        &[
            "compare",
            "--measurement",
            "hyg",
            "--observation",
            "ok",
            "--a",
            "a",
            "--b",
            "b",
            "--selection",
            "--require-better",
            "a",
        ],
        "",
    );
    assert_eq!(code(&sel), Some(0), "{}", stderr(&sel));
    let sel_text = stdout(&sel);
    assert!(
        sel_text.contains("group=- conditions=none without_tags=none"),
        "{sel_text}"
    );
    assert!(sel_text.contains("n=5/5"), "{sel_text}");
    assert!(!sel_text.contains("Some("), "{sel_text}");
    assert!(!sel_text.contains("n=("), "{sel_text}");
    assert!(!sel_text.contains("{}"), "{sel_text}");
    assert!(!sel_text.contains("[]"), "{sel_text}");

    // 4. Mutation --dry-run text has no raw JSON quotes/brackets/nulls.
    let dry_tag = store.run(&["tag", "--tag", "smoke", "1", "--dry-run"], "");
    assert_eq!(code(&dry_tag), Some(0), "{}", stderr(&dry_tag));
    let tag_text = stdout(&dry_tag);
    assert!(!tag_text.contains("[\""), "{tag_text}");
    assert!(!tag_text.contains("null"), "{tag_text}");

    let dry_rm = store.run(&["rm", "1", "--dry-run"], "");
    assert_eq!(code(&dry_rm), Some(0), "{}", stderr(&dry_rm));
    let rm_text = stdout(&dry_rm);
    assert!(!rm_text.contains("[\""), "{rm_text}");
    assert!(!rm_text.contains("null"), "{rm_text}");

    // 5. spec check text has no raw JSON/Debug formatting.
    let dir = store.path.parent().unwrap();
    let spec_path = dir.join("hygiene.toml");
    std::fs::write(
        &spec_path,
        "spec = 1\nmeasurement = \"m\"\ncommand = [\"echo\", \"{mode}\"]\ntimeout = \"5s\"\nrepeat = 2\n[grid]\nmode = [\"fast\", \"slow\"]\n",
    )
    .unwrap();
    let checked = store.run(&["spec", "check", spec_path.to_str().unwrap()], "");
    assert_eq!(code(&checked), Some(0), "{}", stderr(&checked));
    let check_text = stdout(&checked);
    assert!(check_text.contains("mode=fast"), "{check_text}");
    assert!(!check_text.contains("Some("), "{check_text}");
    assert!(!check_text.contains("{\""), "{check_text}");
    assert!(!check_text.contains("[\""), "{check_text}");
}
