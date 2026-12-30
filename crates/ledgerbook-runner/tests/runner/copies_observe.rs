use std::sync::Mutex;
use std::time::Duration;

use ledgerbook::domain::{Direction, Value};
use ledgerbook::store::Filter;
use ledgerbook_runner::{check, RunnerError, COMBINED};
use ledgerbook_spec::{Spec, SpecError};
use ledgerbook_testkit::InMemoryStore;
use sequester::{Execution, Program, Service, Start};

use crate::helpers::{
    copies_spec, names, observation, ok, run_all, runner, Reply, Scripted, OUTPUT, PREDICTOR,
};

/// A run printing one number observation, `name`, in `unit`.
fn printing(name: &str, value: f64, unit: &str) -> String {
    format!(
        r#"{{"measurement":"x","conditions":{{"engine":"e{value}"}},"observations":[{{"name":"{name}","kind":"number","value":{value},"unit":"{unit}","better":"lower"}},{{"name":"ok","kind":"flag","value":true}},{{"name":"note","kind":"text","value":"hi"}}]}}"#
    )
}

fn took(stdout: String, millis: u64) -> Reply {
    Reply::Took { stdout, millis }
}

fn lower(value: f64, unit: &str) -> Value {
    Value::Number {
        value,
        unit: unit.into(),
        better: Direction::LowerIsBetter,
    }
}

/// A program whose every execution waits until `n` executions run at once, for at most a few
/// seconds, and records the most that ran at once.
struct Together {
    n: usize,
    running: Mutex<(usize, usize)>,
    changed: std::sync::Condvar,
}

impl Program for Together {
    fn execute(&self, _: &Start, _: Option<Duration>) -> Result<Execution, sequester::Error> {
        let mut state = self.running.lock().unwrap();
        state.0 += 1;
        state.1 = state.1.max(state.0);
        self.changed.notify_all();
        let (mut state, _) = self
            .changed
            .wait_timeout_while(state, Duration::from_secs(5), |s| s.1 < self.n)
            .unwrap();
        state.0 -= 1;
        Scripted::reply(ok(OUTPUT))
    }

    fn start(&self, _: &Start) -> Result<Box<dyn Service>, sequester::Error> {
        panic!("no service was expected")
    }
}

fn spec_without_grid(extra: &str) -> Spec {
    Spec::parse(&format!(
        "spec = 1\nmeasurement = \"one\"\ncommand = [\"bench\"]\ntimeout = \"10m\"\nrepeat = 2\n{extra}"
    ))
    .expect("a valid spec")
}

const OBSERVE: &str = "[[observe]]\nname = \"peak\"\npointer = \"/memory/peak\"\nunit = \"MiB\"\nbetter = \"lower\"\n[[observe]]\nname = \"ok\"\npointer = \"/ok\"\nkind = \"flag\"\n[[observe]]\nname = \"engine\"\npointer = \"/engine\"\nkind = \"text\"\n";

fn json_output(peak: f64) -> String {
    format!(
        r#"{{"memory": {{"peak": {peak}}}, "ok": true, "engine": "llama", "measurement": "ignored"}}"#
    )
}

#[test]
fn copies_run_at_the_same_time_and_one_run_is_recorded_per_repetition() {
    let program = Together {
        n: 4,
        running: Mutex::new((0, 0)),
        changed: std::sync::Condvar::new(),
    };
    let spec = Spec::parse(
        "spec = 1\nmeasurement = \"many\"\ncommand = [\"bench\"]\ntimeout = \"10m\"\nrepeat = 2\nwarmup = 1\ncopies = 4\n",
    )
    .unwrap();
    let mut store = InMemoryStore::default();
    let recorded = run_all(&spec, &program, &mut store).unwrap();
    assert_eq!(
        program.running.lock().unwrap().1,
        4,
        "the four copies ran at once"
    );
    assert_eq!(recorded.len(), 2, "one run per repetition, none per copy");
    assert!(recorded.iter().all(|run| run.completed));
    assert_eq!(store.list(&Filter::default()).unwrap().len(), 2);
}

#[test]
fn a_run_of_copies_records_their_times_how_many_passed_and_their_numbers_combined() {
    let program = Scripted::with(vec![
        took(printing("prompt_ms", 100.0, "ms"), 100),
        took(printing("prompt_ms", 600.0, "ms"), 900),
        took(printing("prompt_ms", 200.0, "ms"), 200),
    ]);
    let mut store = InMemoryStore::default();
    let recorded = run_all(&copies_spec(3, ""), &program, &mut store).unwrap();
    assert!(recorded[0].completed);
    assert!(program
        .calls
        .lock()
        .unwrap()
        .iter()
        .all(|(words, limit)| words == &["bench"] && *limit == Some(Duration::from_secs(600))));
    let run = store.get(recorded[0].id).unwrap();
    let names: Vec<&str> = run
        .data
        .observations
        .iter()
        .map(|o| o.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "prompt_ms_median",
            "prompt_ms_max",
            "prompt_ms_sum",
            "wall_time",
            "completed",
            "copy_time_median",
            "copy_time_max",
            "copies_passed"
        ],
        "no peak memory, and a copy's flag and text are not recorded"
    );
    let value = |name| observation(&store, recorded[0].id, name).unwrap();
    assert_eq!(value("prompt_ms_median"), lower(200.0, "ms"));
    assert_eq!(value("prompt_ms_max"), lower(600.0, "ms"));
    assert_eq!(value("prompt_ms_sum"), lower(900.0, "ms"));
    assert_eq!(value("copy_time_median"), lower(200.0, "ms"));
    assert_eq!(value("copy_time_max"), lower(900.0, "ms"));
    assert_eq!(
        value("copies_passed"),
        Value::Number {
            value: 3.0,
            unit: "copies".into(),
            better: Direction::HigherIsBetter,
        }
    );
    assert_eq!(value("completed"), Value::Flag(true));
    let conditions = &run.data.conditions;
    assert_eq!(conditions.get("copies").map(String::as_str), Some("3"));
    assert_eq!(conditions.get("command").map(String::as_str), Some("bench"));
    assert!(
        !conditions.contains_key("engine"),
        "the copies' own conditions are not recorded: {conditions:?}"
    );
}

#[test]
fn a_copy_that_fails_fails_the_run_and_the_others_are_still_combined() {
    let program = Scripted::with(vec![
        took(printing("prompt_ms", 100.0, "ms"), 100),
        Reply::Finished {
            stdout: "",
            code: Some(3),
            timed_out: false,
        },
        took(printing("prompt_ms", 300.0, "ms"), 300),
    ]);
    let mut messages = Vec::new();
    let mut store = InMemoryStore::default();
    let recorded = runner(&program)
        .run(&copies_spec(3, ""), &mut store, &mut |line| {
            messages.push(line.to_string())
        })
        .unwrap();
    assert!(!recorded[0].completed);
    assert!(
        messages[0].contains("of 3: exit code 3"),
        "the reason names the copy: {messages:?}"
    );
    let value = |name| observation(&store, recorded[0].id, name);
    assert_eq!(value("completed"), Some(Value::Flag(false)));
    assert_eq!(value("prompt_ms_sum"), Some(lower(400.0, "ms")));
    assert_eq!(value("prompt_ms_median"), Some(lower(200.0, "ms")));
    assert_eq!(
        value("copies_passed"),
        Some(Value::Number {
            value: 2.0,
            unit: "copies".into(),
            better: Direction::HigherIsBetter,
        })
    );
    assert_eq!(
        value("copy_time_max"),
        Some(lower(300.0, "ms")),
        "every copy's time counts, the failed one's (250 ms) too"
    );
    assert_eq!(value("copy_time_median"), Some(lower(250.0, "ms")));
}

#[test]
fn a_number_some_copies_left_out_or_gave_in_another_unit_is_not_combined() {
    let both = |load: f64, unit: &str| {
        format!(
            r#"{{"measurement":"x","observations":[{{"name":"prompt_ms","kind":"number","value":1,"unit":"ms","better":"lower"}},{{"name":"load","kind":"number","value":{load},"unit":"{unit}","better":"lower"}}]}}"#
        )
    };
    for (second, combined) in [
        (both(5000.0, "ms"), vec!["prompt_ms", "load"]),
        (both(5.0, "s"), vec!["prompt_ms"]),
        (printing("prompt_ms", 1.0, "ms"), vec!["prompt_ms"]),
    ] {
        let program = Scripted::with(vec![took(both(4000.0, "ms"), 10), took(second, 10)]);
        let mut store = InMemoryStore::default();
        let recorded = run_all(&copies_spec(2, ""), &program, &mut store).unwrap();
        assert!(recorded[0].completed);
        let expected: Vec<String> = combined
            .iter()
            .flat_map(|name| {
                COMBINED
                    .iter()
                    .map(move |row| format!("{name}{}", row.suffix))
            })
            .collect();
        let names = names(&store, recorded[0].id);
        assert_eq!(&names[..expected.len()], expected, "{names:?}");
        assert_eq!(names[expected.len()], "wall_time", "{names:?}");
    }
}

#[test]
fn a_copy_that_cannot_start_stops_the_spec_and_an_interruption_stops_it_too() {
    let program = Scripted::with(vec![ok(OUTPUT), Reply::NotStarted, ok(OUTPUT)]);
    let mut store = InMemoryStore::default();
    let error = run_all(&copies_spec(3, ""), &program, &mut store).unwrap_err();
    assert!(matches!(error, RunnerError::NotStarted(_)), "{error:?}");
    assert!(store.list(&Filter::default()).unwrap().is_empty());
    let program = Scripted::with(vec![Reply::NotStarted, Reply::Interrupted, ok(OUTPUT)]);
    let error = run_all(&copies_spec(3, ""), &program, &mut store).unwrap_err();
    assert!(matches!(error, RunnerError::Interrupted), "{error:?}");
}

#[test]
fn a_grid_of_copies_starts_as_many_copies_as_each_cell_names() {
    let replies = (0..3).map(|_| ok(OUTPUT)).collect();
    let program = Scripted::with(replies);
    let spec = Spec::parse(
        "spec = 1\nmeasurement = \"many\"\ncommand = [\"bench\"]\ntimeout = \"10m\"\nrepeat = 1\n[grid]\ncopies = [1, 2]\n",
    )
    .unwrap();
    let mut store = InMemoryStore::default();
    let recorded = run_all(&spec, &program, &mut store).unwrap();
    assert_eq!(program.calls.lock().unwrap().len(), 3);
    let copies: Vec<(Option<String>, Option<Value>)> = recorded
        .iter()
        .map(|run| {
            let stored = store.get(run.id).unwrap();
            (
                stored.data.conditions.get("copies").cloned(),
                observation(&store, run.id, "copies_passed"),
            )
        })
        .collect();
    let passed = |n: f64| {
        Some(Value::Number {
            value: n,
            unit: "copies".into(),
            better: Direction::HigherIsBetter,
        })
    };
    assert_eq!(
        copies,
        [
            (Some("1".to_string()), passed(1.0)),
            (Some("2".to_string()), passed(2.0))
        ]
    );
    assert!(
        observation(&store, recorded[0].id, "peak_memory").is_none(),
        "one copy is still copies: no peak memory"
    );
}

#[test]
fn a_copys_output_may_not_use_a_name_the_runner_records_or_combines_into() {
    for name in ["wall_time", "copy_time", "copies_passed", &"n".repeat(125)] {
        let program = Scripted::with(vec![ok(OUTPUT), took(printing(name, 1.0, "ms"), 1)]);
        let mut messages = Vec::new();
        let recorded = runner(&program)
            .run(
                &copies_spec(2, ""),
                &mut InMemoryStore::default(),
                &mut |line| messages.push(line.to_string()),
            )
            .unwrap();
        assert!(!recorded[0].completed, "{name}");
        assert!(
            messages[0].contains("its output uses the name"),
            "{messages:?}"
        );
    }
    let program = Scripted::with(vec![ok(OUTPUT), took(printing("copy_time", 1.0, "ms"), 1)]);
    let recorded = run_all(
        &spec_without_grid(""),
        &program,
        &mut InMemoryStore::default(),
    );
    assert!(
        recorded.unwrap()[0].completed,
        "without copies, copy_time combines into nothing"
    );
}

#[test]
fn observe_entries_read_the_commands_json_as_observations() {
    let program = Scripted::with(vec![took(json_output(812.5), 1), took(json_output(1.0), 1)]);
    let mut store = InMemoryStore::default();
    let recorded = run_all(&spec_without_grid(OBSERVE), &program, &mut store).unwrap();
    assert!(recorded.iter().all(|run| run.completed));
    assert_eq!(
        names(&store, recorded[0].id),
        [
            "peak",
            "ok",
            "engine",
            "wall_time",
            "completed",
            "peak_memory"
        ]
    );
    assert_eq!(
        observation(&store, recorded[0].id, "peak"),
        Some(lower(812.5, "MiB"))
    );
    assert_eq!(
        observation(&store, recorded[0].id, "ok"),
        Some(Value::Flag(true))
    );
    assert_eq!(
        observation(&store, recorded[0].id, "engine"),
        Some(Value::Text("llama".into()))
    );
}

#[test]
fn a_run_whose_equals_value_differs_is_not_completed_and_says_what_it_must_be() {
    let spec = spec_without_grid(
        "[[observe]]\nname = \"status\"\npointer = \"/status\"\nunit = \"code\"\nequals = 0\n",
    );
    let program = Scripted::with(vec![
        took(r#"{"status": 0}"#.to_string(), 1),
        took(r#"{"status": 1}"#.to_string(), 1),
    ]);
    let mut messages = Vec::new();
    let mut store = InMemoryStore::default();
    let recorded = runner(&program)
        .run(&spec, &mut store, &mut |line| {
            messages.push(line.to_string())
        })
        .unwrap();
    let passed: Vec<bool> = recorded.iter().map(|run| run.completed).collect();
    assert_eq!(passed, [true, false]);
    assert!(
        messages[1].contains("'/status' is 1 where observe 'status' must be 0"),
        "{messages:?}"
    );
    assert_eq!(
        observation(&store, recorded[0].id, "status"),
        Some(Value::Number {
            value: 0.0,
            unit: "code".into(),
            better: Direction::NoPreference,
        }),
        "a passing run keeps its value"
    );
}

#[test]
fn a_pointer_that_finds_nothing_or_output_that_is_not_json_fails_the_run_and_names_why() {
    let renamed = r#"{"memory": {"peak_mib": 812}, "ok": true, "engine": "llama"}"#.to_string();
    let program = Scripted::with(vec![took(renamed, 1), ok("took 8 ms")]);
    let mut messages = Vec::new();
    let mut store = InMemoryStore::default();
    let recorded = runner(&program)
        .run(&spec_without_grid(OBSERVE), &mut store, &mut |line| {
            messages.push(line.to_string())
        })
        .unwrap();
    assert!(recorded.iter().all(|run| !run.completed));
    assert!(
        messages[0].contains("'/memory/peak' found nothing"),
        "{messages:?}"
    );
    assert!(messages[1].contains("not JSON"), "{messages:?}");
    assert_eq!(
        names(&store, recorded[0].id),
        ["wall_time", "completed", "peak_memory"],
        "what the pointers did find is not kept"
    );
}

#[test]
fn with_output_none_a_command_that_prints_nothing_or_text_passes_with_what_the_runner_records() {
    let program = Scripted::with(vec![ok(""), ok("took 8 ms, not JSON")]);
    let mut store = InMemoryStore::default();
    let recorded = run_all(
        &spec_without_grid("output = \"none\""),
        &program,
        &mut store,
    )
    .unwrap();
    assert_eq!(recorded.len(), 2);
    assert!(recorded.iter().all(|run| run.completed));
    for run in &recorded {
        assert_eq!(
            names(&store, run.id),
            ["wall_time", "completed", "peak_memory"]
        );
    }
    assert!(program
        .stdouts
        .lock()
        .unwrap()
        .iter()
        .all(|to| *to == sequester::Stdout::Discard));
}

#[test]
fn with_output_none_a_command_that_exits_1_does_not_pass_and_names_its_exit_code() {
    let failing = Reply::Finished {
        stdout: "",
        code: Some(1),
        timed_out: false,
    };
    let program = Scripted::with(vec![failing, ok("")]);
    let mut messages = Vec::new();
    let mut store = InMemoryStore::default();
    let recorded = runner(&program)
        .run(
            &spec_without_grid("output = \"none\""),
            &mut store,
            &mut |line| messages.push(line.to_string()),
        )
        .unwrap();
    assert!(!recorded[0].completed);
    assert!(recorded[1].completed);
    assert!(messages[0].contains("exit code 1"), "{messages:?}");
}

#[test]
fn a_spec_that_reads_its_output_keeps_it() {
    let program = Scripted::with(vec![ok(OUTPUT), ok(OUTPUT)]);
    run_all(
        &spec_without_grid(""),
        &program,
        &mut InMemoryStore::default(),
    )
    .unwrap();
    assert!(program
        .stdouts
        .lock()
        .unwrap()
        .iter()
        .all(|to| *to == sequester::Stdout::Keep));
}

#[test]
fn copies_read_their_json_with_observe_and_combine_its_numbers() {
    let program = Scripted::with(vec![
        took(json_output(100.0), 1),
        took(json_output(300.0), 1),
        took(
            r#"{"memory": {}, "ok": true, "engine": "x"}"#.to_string(),
            1,
        ),
    ]);
    let mut store = InMemoryStore::default();
    let recorded = run_all(&copies_spec(3, OBSERVE), &program, &mut store).unwrap();
    assert!(
        !recorded[0].completed,
        "a copy whose pointer found nothing failed"
    );
    assert_eq!(
        names(&store, recorded[0].id),
        [
            "peak_median",
            "peak_max",
            "peak_sum",
            "wall_time",
            "completed",
            "copy_time_median",
            "copy_time_max",
            "copies_passed"
        ]
    );
    assert_eq!(
        observation(&store, recorded[0].id, "peak_sum"),
        Some(lower(400.0, "MiB"))
    );
}

#[test]
fn a_run_of_copies_records_what_the_table_of_combinations_says() {
    let program = Scripted::with(vec![took(json_output(2.0), 1), took(json_output(4.0), 1)]);
    let mut store = InMemoryStore::default();
    let recorded = run_all(&copies_spec(2, OBSERVE), &program, &mut store).unwrap();
    let listed: Vec<String> = COMBINED
        .iter()
        .map(|row| format!("peak{}", row.suffix))
        .collect();
    let combined: Vec<String> = names(&store, recorded[0].id)
        .into_iter()
        .filter(|name| name.starts_with("peak"))
        .collect();
    assert_eq!(combined, listed, "the table and the runner disagree");
    let mut suffixes: Vec<&str> = COMBINED.iter().map(|row| row.suffix).collect();
    suffixes.sort_unstable();
    suffixes.dedup();
    assert_eq!(suffixes.len(), COMBINED.len());
    assert!(COMBINED.iter().all(|row| !row.when.is_empty()));
}

#[test]
fn an_observe_name_the_runner_records_or_combines_into_is_refused_before_anything_runs() {
    let entry = |name: &str, kind: &str| {
        format!("[[observe]]\nname = \"{name}\"\npointer = \"/x\"\n{kind}\n")
    };
    let number = "unit = \"ms\"";
    let refused = [
        spec_without_grid(&entry("wall_time", number)),
        spec_without_grid(&entry("copies_passed", "kind = \"flag\"")),
        copies_spec(2, &entry("copy_time", number)),
        copies_spec(2, &entry(&"n".repeat(122), number)),
    ];
    for spec in &refused {
        assert!(
            matches!(check(spec), Err(SpecError::Invalid(_))),
            "{:?} should be refused",
            spec.observe
        );
        let program = Scripted::default();
        let error = run_all(spec, &program, &mut InMemoryStore::default()).unwrap_err();
        assert!(matches!(error, RunnerError::Spec(_)), "{error:?}");
        assert!(program.calls.lock().unwrap().is_empty());
    }
    for spec in [
        spec_without_grid(&entry("copy_time", number)),
        spec_without_grid(&entry(&"n".repeat(122), number)),
        copies_spec(2, &entry("copy_time", "kind = \"flag\"")),
        copies_spec(2, &entry(&"n".repeat(121), number)),
    ] {
        assert!(check(&spec).is_ok(), "{:?}", spec.observe);
    }
}

#[test]
fn a_prediction_of_an_observe_entry_is_checked_against_its_kind_and_unit() {
    let predictor = |of: &str, unit: &str| {
        PREDICTOR
            .replace("service_peak_memory", of)
            .replace("MiB", unit)
            .replace(" \"{model}\"", "")
    };
    let ok_spec = spec_without_grid(&format!("{OBSERVE}{}", predictor("peak", "GiB")));
    assert!(check(&ok_spec).is_ok());
    let program = Scripted::with(vec![took(json_output(512.0), 1), took(json_output(1.0), 1)])
        .with_predictor("predict", (0..2).map(|_| ok(r#"{"total": 1}"#)).collect());
    let mut store = InMemoryStore::default();
    let recorded = run_all(&ok_spec, &program, &mut store).unwrap();
    assert_eq!(
        observation(&store, recorded[0].id, "estimate"),
        Some(Value::Predicted {
            predicted: 1024.0,
            measured: 512.0,
            unit: "MiB".into(),
        })
    );
    for (of, unit) in [("ok", "MiB"), ("peak", "ms"), ("missing", "MiB")] {
        let spec = spec_without_grid(&format!("{OBSERVE}{}", predictor(of, unit)));
        assert!(
            matches!(check(&spec), Err(SpecError::Invalid(_))),
            "{of} in {unit} should be refused"
        );
    }
}

#[test]
fn invalid_command_json_and_duplicate_copy_observations_record_not_completed_without_aborting_batch(
) {
    let dup_obs = r#"{"measurement":"x","observations":[{"name":"t","kind":"number","value":1,"unit":"ms","better":"lower"},{"name":"t","kind":"number","value":2,"unit":"ms","better":"lower"}]}"#;
    let bad_cond = r#"{"measurement":"x","conditions":{"bad key":"v"},"observations":[{"name":"t","kind":"number","value":1,"unit":"ms","better":"lower"}]}"#;
    let parsed = Spec::parse(
        r#"
        spec = 1
        measurement = "m"
        command = ["bench"]
        timeout = "5s"
        repeat = 3
        "#,
    )
    .unwrap();
    let program = Scripted::with(vec![ok(dup_obs), ok(bad_cond), ok(OUTPUT)]);
    let mut store = InMemoryStore::default();
    let recorded = run_all(&parsed, &program, &mut store).unwrap();
    assert_eq!(
        recorded.iter().map(|r| r.completed).collect::<Vec<_>>(),
        [false, false, true]
    );

    let copy_spec = Spec::parse(
        r#"
        spec = 1
        measurement = "m"
        command = ["bench"]
        timeout = "5s"
        repeat = 2
        copies = 2
        "#,
    )
    .unwrap();
    let program = Scripted::with(vec![ok(dup_obs), ok(OUTPUT), ok(OUTPUT), ok(OUTPUT)]);
    let mut store = InMemoryStore::default();
    let recorded = run_all(&copy_spec, &program, &mut store).unwrap();
    assert_eq!(
        recorded.iter().map(|r| r.completed).collect::<Vec<_>>(),
        [false, true]
    );
}
