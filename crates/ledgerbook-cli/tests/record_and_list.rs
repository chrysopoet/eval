//! End-to-end tests for `record`, `run`, `list`, `show`, and `measurement list`.

mod common;

use std::process::Output;

use common::*;

#[test]
fn a_recorded_run_is_listed() {
    let store = Store::new("list");
    let id = store.record_ms("cold-load", "devstral", 8944.0);
    assert_eq!(id, "1");
    let listed = store.run(&["list", "--measurement", "cold-load"], "");
    let text = stdout(&listed);
    assert_eq!(code(&listed), Some(0));
    assert!(text.contains("cold-load"), "{text}");
    assert!(text.contains("prompt_ms=8944 ms"), "{text}");
}

#[test]
fn show_prints_the_run_with_machine_conditions() {
    let store = Store::new("show");
    store.record_ms("cold-load", "g", 1.0);
    let shown = store.run(&["show", "1"], "");
    let text = stdout(&shown);
    assert_eq!(code(&shown), Some(0));
    assert!(text.contains("measurement: cold-load"), "{text}");
    assert!(
        text.contains("  os="),
        "machine condition is recorded: {text}"
    );
    assert!(text.contains("  prompt_ms=1 ms"), "{text}");
}

#[test]
fn a_run_measured_earlier_is_recorded_with_its_own_time() {
    let store = Store::new("own-time");
    let run = r#"{"measurement":"m","recorded_at_ms":1764433831000,"observations":[{"name":"ok","kind":"flag","value":true}]}"#;
    assert_eq!(code(&store.run(&["record"], run)), Some(0));
    let shown = store.run(&["--json", "show", "1"], "");
    let json: serde_json::Value = serde_json::from_str(&stdout(&shown)).unwrap();
    assert_eq!(json["recorded_at_ms"], 1_764_433_831_000_i64, "{json}");
}

#[test]
fn a_condition_flag_is_recorded_and_filters_the_list() {
    let store = Store::new("conditions");
    let input = r#"{"measurement":"m","observations":[{"name":"x","kind":"flag","value":true}]}"#;
    assert!(store
        .run(&["record", "--condition", "cache=cold"], input)
        .status
        .success());
    assert!(store
        .run(&["record", "--condition", "cache=warm"], input)
        .status
        .success());
    let cold = store.run(&["list", "--condition", "cache=cold"], "");
    let lines: Vec<_> = stdout(&cold).lines().map(str::to_string).collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("x=pass"));
}

#[test]
fn invalid_input_exits_2_and_stores_nothing() {
    let store = Store::new("invalid");
    let refused = store.run(&["record"], "{not json");
    assert_eq!(code(&refused), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("malformed run"));
    let duplicate = r#"{"measurement":"m","observations":[{"name":"x","kind":"flag","value":true},{"name":"x","kind":"flag","value":false}]}"#;
    let refused = store.run(&["record"], duplicate);
    assert_eq!(code(&refused), Some(2));
    assert!(
        stdout(&store.run(&["list"], "")).is_empty(),
        "a refused run is not stored"
    );
}

#[test]
fn run_records_the_run_its_command_prints_with_the_command_line() {
    let store = Store::new("run-records");
    let printing = Printing::new(COLD_LOAD);
    let output = store.run(&printing.after(&["run", "--"]), "");
    assert_eq!(
        code(&output),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let listed = store.run(&["list", "--measurement", "cold-load"], "");
    assert!(
        stdout(&listed).contains("prompt_ms=8944 ms"),
        "{}",
        stdout(&listed)
    );
    let shown = store.run(&["show", "1"], "");
    assert!(stdout(&shown).contains("command"), "{}", stdout(&shown));
}

#[test]
fn run_stores_nothing_when_the_command_fails_and_exits_1() {
    let store = Store::new("run-fails");
    let output = store.run(&["--json", "run", "--", SHELL, SHELL_FLAG, &exiting(3)], "");
    assert_eq!(code(&output), Some(1));
    assert!(
        stderr(&output).contains("command_failed"),
        "{}",
        stdout(&output)
    );
    let listed = store.run(&["list"], "");
    assert!(
        !stdout(&listed).contains("cold-load"),
        "{}",
        stdout(&listed)
    );
}

#[test]
fn run_refuses_output_that_is_not_a_run_and_stores_nothing() {
    let store = Store::new("run-bad-output");
    let printing = Printing::new("took 8944 ms");
    let output = store.run(&printing.after(&["--json", "run", "--"]), "");
    assert_eq!(code(&output), Some(1));
    assert!(
        stderr(&output).contains("command_output_invalid"),
        "{}",
        stdout(&output)
    );
    let listed = store.run(&["list"], "");
    assert!(stdout(&listed).trim().is_empty(), "{}", stdout(&listed));
}

#[test]
fn run_without_a_command_exits_2() {
    let store = Store::new("run-no-command");
    let output = store.run(&["run"], "");
    assert_eq!(code(&output), Some(2));
}

#[test]
fn run_of_a_missing_program_exits_1_with_its_own_code() {
    let store = Store::new("run-missing");
    let output = store.run(
        &["--json", "run", "--", "ledgerbook-no-such-program-here"],
        "",
    );
    assert_eq!(code(&output), Some(1));
    assert!(
        stderr(&output).contains("command_not_started"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn text_output_rounds_numbers_and_json_keeps_them() {
    let store = Store::new("rounding");
    let run = r#"{"measurement":"m","group":"g","observations":[{"name":"wall_time","kind":"number","value":16.242583500000002,"unit":"ms","better":"lower"}]}"#;
    assert_eq!(code(&store.run(&["record"], run)), Some(0));
    let text = store.run(
        &[
            "summary",
            "--measurement",
            "m",
            "--observation",
            "wall_time",
        ],
        "",
    );
    assert!(stdout(&text).contains("median=16.243"), "{}", stdout(&text));
    assert!(!stdout(&text).contains("16.2425"), "{}", stdout(&text));
    let json = store.run(
        &[
            "--json",
            "summary",
            "--measurement",
            "m",
            "--observation",
            "wall_time",
        ],
        "",
    );
    assert!(
        stdout(&json).contains("16.242583500000002"),
        "{}",
        stdout(&json)
    );
}

mod list_limit {
    use ledgerbook::store::record;
    use ledgerbook_sqlite::SqliteStore;
    use ledgerbook_testkit::number_run;

    use super::*;

    /// A store of `count` runs: run `n` has the value `n`, and the measurement `m{n % 2}`.
    fn store_of(name: &str, count: usize) -> Store {
        let store = Store::new(name);
        let mut sqlite = SqliteStore::open(&store.path).expect("open the store");
        for n in 1..=count {
            let measurement = format!("m{}", n % 2);
            record(&mut sqlite, number_run(&measurement, Some("g"), n as f64)).expect("record");
        }
        store
    }

    fn listed(store: &Store, args: &[&str]) -> (Vec<i64>, bool, Output) {
        let mut all = vec!["--json", "list"];
        all.extend_from_slice(args);
        let output = store.run(&all, "");
        assert_eq!(code(&output), Some(0), "{}", stderr(&output));
        let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
        let ids = value["runs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect();
        (ids, value["truncated"].as_bool().unwrap(), output)
    }

    #[test]
    fn list_shows_the_newest_1000_by_default_and_says_what_it_left_out() {
        let store = store_of("list-default", 1001);
        let (ids, truncated, output) = listed(&store, &[]);
        assert_eq!(ids.len(), 1000);
        assert_eq!(
            (ids[0], ids[999]),
            (2, 1001),
            "the oldest run is the one left out, and the rest keep their order"
        );
        assert!(truncated);
        assert!(stderr(&output).is_empty());
        // The text form says the same on the standard error, and prints 1000 lines.
        let text = store.run(&["list"], "");
        assert_eq!(stdout(&text).lines().count(), 1000);
        assert!(
            stderr(&text).contains("--limit N or --all"),
            "{}",
            stderr(&text)
        );
    }

    #[test]
    fn all_lists_every_run_and_says_nothing_was_left_out() {
        let store = store_of("list-all", 1001);
        let (ids, truncated, output) = listed(&store, &["--all"]);
        assert_eq!((ids.len(), ids[0], truncated), (1001, 1, false));
        assert_eq!(stderr(&output), "");
    }

    #[test]
    fn a_limit_keeps_the_newest_runs_in_time_order() {
        let store = store_of("list-limit", 10);
        let (ids, truncated, _) = listed(&store, &["--limit", "3"]);
        assert_eq!((ids, truncated), (vec![8, 9, 10], true));
        // A limit that is exactly the number of runs leaves nothing out, and neither does a larger one.
        for limit in ["10", "11", "5000"] {
            let (ids, truncated, output) = listed(&store, &["--limit", limit]);
            assert_eq!((ids.len(), truncated), (10, false), "--limit {limit}");
            assert_eq!(stderr(&output), "");
        }
    }

    #[test]
    fn a_limit_applies_to_the_runs_that_match_the_filter() {
        let store = store_of("list-filtered", 10);
        let (ids, truncated, _) = listed(&store, &["--measurement", "m0", "--limit", "2"]);
        assert_eq!(
            (ids, truncated),
            (vec![8, 10], true),
            "the newest two runs of m0 (the even ones)"
        );
        let (ids, truncated, _) = listed(&store, &["--measurement", "m1", "--limit", "5"]);
        assert_eq!((ids.len(), truncated), (5, false));
    }

    #[test]
    fn a_limit_of_nothing_and_a_limit_with_all_are_refused() {
        let store = store_of("list-refused", 2);
        for args in [
            vec!["list", "--limit", "0"],
            vec!["list", "--limit", "x"],
            vec!["list", "--limit", "2", "--all"],
        ] {
            let output = store.run(&args, "");
            assert_eq!(code(&output), Some(2), "{args:?}");
            assert!(
                stderr(&output).starts_with("ledgerbook: "),
                "{}",
                stderr(&output)
            );
        }
    }

    #[test]
    fn the_store_itself_holds_no_more_than_the_limit() {
        // The limit is the store's: a store of 1001 runs asked for 3 returns 3, not 1001 cut by the caller.
        let store = store_of("list-store", 1001);
        let sqlite = SqliteStore::open(&store.path).unwrap();
        let filter = ledgerbook::store::Filter {
            limit: Some(3),
            ..Default::default()
        };
        assert_eq!(sqlite.list(&filter).unwrap().len(), 3);
    }
}

#[test]
fn measurement_list_says_what_the_store_holds() {
    let store = store_of_two_measurements("measurement-list");
    let document = schema_document();
    let listed = store.run(&["--json", "measurement", "list"], "");
    assert_eq!(code(&listed), Some(0), "{}", stderr(&listed));
    assert_matches(&document, "measurement_list", &stdout(&listed));
    let all = json_of(&stdout(&listed));
    let m = &all["measurements"][0];
    assert_eq!(m["measurement"], "m");
    assert_eq!(m["runs"], 3);
    assert_eq!(m["groups"], serde_json::json!(["a", "b"]));
    assert_eq!(m["batches"], 0);
    assert_eq!(m["last_batch"], serde_json::Value::Null);
    assert_eq!(
        m["observations"],
        serde_json::json!([
            { "name": "prompt_ms", "kind": "number", "unit": "ms", "better": "lower", "runs": 3 },
            { "name": "completed", "kind": "flag", "unit": null, "better": null, "runs": 3 },
        ])
    );
    assert_eq!(all["measurements"][1]["measurement"], "other");

    let one = json_of(&stdout(&store.run(
        &["--json", "measurement", "list", "--measurement", "other"],
        "",
    )));
    assert_eq!(one["measurements"].as_array().unwrap().len(), 1);

    let text = stdout(&store.run(&["measurement", "list"], ""));
    assert!(text.starts_with("m\t3 runs\t"), "{text}");
    assert!(text.contains("  groups: a, b\n"), "{text}");
    assert!(
        text.contains(
            "  observations: prompt_ms (number, ms, lower is better), completed (flag)\n"
        ),
        "{text}"
    );
}

#[test]
fn measurement_list_names_the_last_batch_of_a_spec_run() {
    let store = Store::new("measurement-list-batch");
    let dir = tempfile::tempdir().unwrap();
    let script = write_script(dir.path(), "echo", r#"{"x": 1}"#, 0);
    let spec = dir.path().join("spec.toml");
    std::fs::write(
        &spec,
        format!(
            "spec = 1\nmeasurement = \"echo\"\ncommand = {}\ntimeout = \"10s\"\nrepeat = 1\n\n[[observe]]\nname = \"x\"\npointer = \"/x\"\nunit = \"count\"\n",
            spec_command(&script)
        ),
    )
    .unwrap();
    let ran = store.run(&["--json", "spec", "run", spec.to_str().unwrap()], "");
    assert_eq!(code(&ran), Some(0), "{}", stderr(&ran));
    let batch = json_of(&stdout(&ran))["batch"].clone();
    let listed = json_of(&stdout(&store.run(&["--json", "measurement", "list"], "")));
    assert_eq!(listed["measurements"][0]["last_batch"], batch);
    assert_eq!(listed["measurements"][0]["batches"], 1);
    let detail = &listed["measurements"][0]["batch_details"][0];
    assert_eq!(detail["id"], batch);
    assert_eq!(detail["runs"], 1);
    assert!(detail["first_recorded_ms"].is_i64());
    let compact = json_of(&stdout(
        &store.run(&["--json", "measurement", "list", "--compact"], ""),
    ));
    assert!(compact["measurements"][0].get("batch_details").is_none());
    assert_eq!(compact["measurements"][0]["last_batch"], batch);
    let text = stdout(&store.run(&["measurement", "list"], ""));
    assert!(text.contains(&format!("  batch {}\t", batch.as_str().unwrap())));
}

#[test]
fn a_wrong_measurement_or_observation_is_refused_with_the_names_that_exist() {
    let store = store_of_two_measurements("wrong-names");
    let document = schema_document();
    for (args, wanted, known) in [
        (
            &["summary", "--measurement", "mm"][..],
            "unknown_measurement",
            serde_json::json!(["m", "other"]),
        ),
        (
            &["summary", "--measurement", "m", "--observation", "prompt"],
            "unknown_observation",
            serde_json::json!(["completed", "prompt_ms"]),
        ),
        (
            &[
                "compare",
                "--measurement",
                "m",
                "--observation",
                "prompt",
                "--a",
                "a",
                "--b",
                "b",
            ],
            "unknown_observation",
            serde_json::json!(["completed", "prompt_ms"]),
        ),
        (
            &[
                "report",
                "--measurement",
                "mm",
                "--observation",
                "prompt_ms",
            ],
            "unknown_measurement",
            serde_json::json!(["m", "other"]),
        ),
        (
            &[
                "report",
                "--measurement",
                "m",
                "--observation",
                "prompt_ms",
                "--baseline",
                "c",
            ],
            "no_such_group",
            serde_json::json!(["a", "b"]),
        ),
        (
            &[
                "compare",
                "--measurement",
                "m",
                "--observation",
                "prompt_ms",
                "--a",
                "a",
                "--b",
                "c",
            ],
            "no_such_group",
            serde_json::json!(["a", "b"]),
        ),
    ] {
        let mut with_json = vec!["--json"];
        with_json.extend_from_slice(args);
        let refused = store.run(&with_json, "");
        assert_eq!(code(&refused), Some(2), "{args:?}");
        assert!(stdout(&refused).is_empty(), "{args:?}");
        assert_matches(&document, "error", &stderr(&refused));
        let error = json_of(&stderr(&refused));
        assert_eq!(error["error"]["code"], wanted, "{args:?}");
        assert_eq!(error["error"]["known"], known, "{args:?}");

        let plain = stderr(&store.run(args, ""));
        assert_eq!(plain.lines().count(), 1, "{plain}");
        for name in known.as_array().unwrap() {
            assert!(plain.contains(name.as_str().unwrap()), "{plain}");
        }
    }
}

#[test]
fn names_that_exist_with_filters_that_leave_no_run_are_an_empty_answer() {
    let store = store_of_two_measurements("empty-filter");
    let empty = store.run(
        &["--json", "summary", "--measurement", "m", "--group", "nope"],
        "",
    );
    assert_eq!(code(&empty), Some(0), "{}", stderr(&empty));
    assert!(stderr(&empty).is_empty());
    let text = store.run(&["summary", "--measurement", "m", "--group", "nope"], "");
    assert!(stderr(&text).contains("no run of 'm'"));
    assert_matches(&schema_document(), "summary", &stdout(&empty));
}

#[test]
fn times_are_shown_in_utc_and_list_shows_the_time_and_batch() {
    let store = Store::new("times");
    let run = r#"{"measurement":"m","recorded_at_ms":1796570376310,"conditions":{"batch":"b1"},"observations":[{"name":"x","kind":"flag","value":true}]}"#;
    assert_eq!(code(&store.run(&["record"], run)), Some(0));
    let shown = stdout(&store.run(&["show", "1"], ""));
    assert!(
        shown.contains("recorded at: 2026-12-06T15:19:36.310Z\n"),
        "{shown}"
    );
    let listed = stdout(&store.run(&["list"], ""));
    assert!(
        listed.starts_with("1\t2026-12-06T15:19:36Z\tm\t-\tb1\tx=pass"),
        "{listed}"
    );
}

#[test]
fn a_cut_list_counts_its_runs_in_words() {
    let store = Store::new("cut-words");
    store.record_ms("m", "g", 1.0);
    store.record_ms("m", "g", 2.0);
    let one = stderr(&store.run(&["list", "--limit", "1"], ""));
    assert!(one.contains("showing the newest run;"), "{one}");
}

#[test]
fn record_validates_input_and_flags_before_creating_database() {
    let dir = tempfile::Builder::new()
        .prefix("ledgerbook-record-validate-")
        .tempdir()
        .unwrap();

    // Bad JSON
    let db1 = dir.path().join("nested1/bad-json.db");
    let out1 = Store::at(db1.clone()).run(&["record"], "{not json");
    assert_eq!(code(&out1), Some(2), "{}", stderr(&out1));
    assert!(!db1.exists(), "bad JSON must not create db");
    assert!(
        !db1.parent().unwrap().exists(),
        "bad JSON must not create parent dir"
    );

    // Bad --condition flag
    let db2 = dir.path().join("nested2/bad-flag.db");
    let out2 = Store::at(db2.clone()).run(&["record", "--condition", "missing_equals"], FLAG_RUN);
    assert_eq!(code(&out2), Some(2), "{}", stderr(&out2));
    assert!(!db2.exists(), "bad flag must not create db");

    // Valid JSON, invalid domain (empty observations)
    let db3 = dir.path().join("nested3/bad-domain.db");
    let out3 = Store::at(db3.clone()).run(&["record"], r#"{"measurement":"m","observations":[]}"#);
    assert_eq!(code(&out3), Some(2), "{}", stderr(&out3));
    assert!(!db3.exists(), "domain validation error must not create db");
}
