use std::cell::Cell as StdCell;
use std::io;
use std::sync::Mutex;
use std::time::Duration;

use ledgerbook::domain::{Direction, Observation, Value};
use ledgerbook::store::Filter;
use ledgerbook_runner::{
    check, CopiesRule, HttpClient, HttpReply, Method, Request, RunnerError, MAX_BODY_FILE, RECORDED,
};
use ledgerbook_spec::{Spec, SpecError};
use ledgerbook_testkit::InMemoryStore;

use crate::helpers::{
    assert_as_listed, copies_spec, names, observation, ok, run_all, run_with_http, runner,
    runner_with, six_ok, spec, FixedHttp, LoggingHttp, NeverReady, NoHttp, ReadyAfter, Reply,
    Scripted, Svc, OUTPUT, PREDICTOR, SERVICE,
};

fn spec_with_service(lifetime: &str) -> Spec {
    spec(&format!("{SERVICE}lifetime = \"{lifetime}\"\n"))
}

fn predicted_spec(predictor: &str) -> Spec {
    spec(&format!("{SERVICE}lifetime = \"run\"\n{predictor}"))
}

fn serviced_spec(lifetime: &str, extra: &str) -> Spec {
    Spec::parse(&format!(
        "spec = 1\nmeasurement = \"load\"\ntimeout = \"10m\"\nrepeat = 2\nwarmup = 1\n{extra}\n[http]\nurl = \"http://example.test/v1\"\nmethod = \"POST\"\nbody = \"hi {{model}}\"\n{SERVICE}lifetime = \"{lifetime}\"\n[grid]\nmodel = [\"a\", \"b\"]\n"
    ))
    .expect("a valid spec")
}

#[test]
fn a_cell_lifetime_starts_one_service_per_cell_and_stops_it_after_the_cell() {
    let program = Scripted::with(six_ok());
    let mut store = InMemoryStore::default();
    run_with_http(
        &spec_with_service("cell"),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap();
    assert_eq!(
        program.events(),
        [
            "start srv a",
            "run",
            "run",
            "run",
            "stop",
            "start srv b",
            "run",
            "run",
            "run",
            "stop",
        ]
    );
}

#[test]
fn a_run_lifetime_starts_and_stops_a_service_around_every_run() {
    let program = Scripted::with(six_ok());
    let mut store = InMemoryStore::default();
    let recorded = run_with_http(
        &spec_with_service("run"),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap();
    let events = program.events();
    assert_eq!(events.len(), 18, "{events:?}");
    for attempt in events.chunks(3) {
        assert!(
            attempt[0].starts_with("start srv ") && attempt[1] == "run" && attempt[2] == "stop",
            "{events:?}"
        );
    }
    assert!(names(&store, recorded[0].id).contains(&"service_ready".to_string()));
}

#[test]
fn a_cell_service_has_no_ready_time_because_its_start_belongs_to_no_run() {
    let program = Scripted::with(six_ok());
    let mut store = InMemoryStore::default();
    let recorded = run_with_http(
        &spec_with_service("cell"),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap();
    assert!(!names(&store, recorded[0].id).contains(&"service_ready".to_string()));
}

#[test]
fn the_service_command_is_a_condition_of_the_run() {
    let program = Scripted::with(six_ok());
    let mut store = InMemoryStore::default();
    let recorded = run_with_http(
        &spec_with_service("cell"),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap();
    let run = store.get(recorded[2].id).unwrap();
    assert_eq!(
        run.data.conditions.get("service").map(String::as_str),
        Some("srv b")
    );
}

#[test]
fn the_runner_waits_until_the_ready_url_answers() {
    let program = Scripted::with(six_ok());
    let http = ReadyAfter(StdCell::new(3));
    let mut store = InMemoryStore::default();
    let recorded = run_with_http(&spec_with_service("cell"), &program, &http, &mut store).unwrap();
    assert!(recorded.iter().all(|run| run.completed));
}

#[test]
fn lines_with_a_cell_service_are_kept_after_it_stops_with_its_peak_memory() {
    let text = format!(
        "spec = 1\nmeasurement = \"cases\"\ncommand = [\"run-cases\", \"{{model}}\"]\ntimeout = \"10m\"\nrepeat = 2\noutput = \"lines\"\ngroup = \"g\"\n[grid]\nmodel = [\"a\"]\n{SERVICE}lifetime = \"cell\"\n"
    );
    let program = Scripted {
        replies: Mutex::new(vec![ok(OUTPUT), ok(OUTPUT)].into()),
        ..Scripted::default()
    };
    let mut store = InMemoryStore::default();
    let recorded = runner_with(&program, &FixedHttp(200))
        .run(
            &Spec::parse(&text).expect("a valid spec"),
            &mut store,
            &mut |_| {},
        )
        .unwrap();
    assert_eq!(recorded.len(), 2);
    assert!(recorded.iter().all(|run| run.completed));
    // The service is started once for the cell, and stopped after its command's runs.
    assert_eq!(program.events(), ["start srv a", "run", "run", "stop"]);
    for run in &recorded {
        assert!(
            observation(&store, run.id, "service_peak_memory").is_some(),
            "a line run recorded while its service was up has no peak memory"
        );
    }
}

#[test]
fn a_service_that_is_never_ready_makes_not_completed_runs_without_running_the_command() {
    let program = Scripted::default();
    let text = format!("{SERVICE}lifetime = \"cell\"\n").replace("5m", "1ms");
    let mut store = InMemoryStore::default();
    let recorded = run_with_http(&spec(&text), &program, &NeverReady, &mut store).unwrap();
    assert_eq!(recorded.len(), 4);
    assert!(recorded.iter().all(|run| !run.completed));
    assert!(
        !program.events().contains(&"run".to_string()),
        "{:?}",
        program.events()
    );
    assert_eq!(
        names(&store, recorded[0].id),
        ["completed", "service_peak_memory", "service_peak_footprint"]
    );
    // The service of each cell was started and stopped, and the spec went on to the next cell.
    assert_eq!(
        program.events(),
        ["start srv a", "stop", "start srv b", "stop"]
    );
}

#[test]
fn a_service_that_exits_before_it_is_ready_makes_not_completed_runs_with_the_reason() {
    let program = Scripted::default().with_services(vec![Svc::Exits(Some(3)), Svc::Up]);
    let mut messages = Vec::new();
    let mut store = InMemoryStore::default();
    let program = Scripted {
        replies: Mutex::new(vec![ok(OUTPUT), ok(OUTPUT), ok(OUTPUT)].into()),
        ..program
    };
    let recorded = runner_with(&program, &FixedHttp(200))
        .run(&spec_with_service("cell"), &mut store, &mut |line| {
            messages.push(line.to_string())
        })
        .unwrap();
    assert!(recorded[..2].iter().all(|run| !run.completed));
    assert!(
        recorded[2..].iter().all(|run| run.completed),
        "the next cell has its own service"
    );
    assert!(
        messages.iter().any(|m| m.contains("exited with code 3")),
        "{messages:?}"
    );
}

#[test]
fn a_service_program_that_cannot_start_stops_the_spec_and_keeps_the_runs_before_it() {
    let program = Scripted::with(six_ok()).with_services(vec![Svc::Up, Svc::CannotStart]);
    let mut store = InMemoryStore::default();
    let error = run_with_http(
        &spec_with_service("cell"),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap_err();
    assert!(
        matches!(error, RunnerError::ServiceNotStarted(_)),
        "{error:?}"
    );
    assert_eq!(store.list(&Filter::default()).unwrap().len(), 2);
    assert_eq!(program.events().last().map(String::as_str), Some("stop"));
}

#[test]
fn the_service_is_stopped_when_the_command_cannot_start() {
    let program = Scripted::with(vec![Reply::NotStarted]);
    let mut store = InMemoryStore::default();
    let error = run_with_http(
        &spec_with_service("cell"),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap_err();
    assert!(matches!(error, RunnerError::NotStarted(_)), "{error:?}");
    assert_eq!(program.events(), ["start srv a", "run", "stop"]);
}

#[test]
fn an_interruption_while_the_command_runs_stops_the_service_and_returns() {
    let program = Scripted::with(vec![ok(OUTPUT), Reply::Interrupted]);
    let mut store = InMemoryStore::default();
    let error = run_with_http(
        &spec_with_service("cell"),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap_err();
    assert!(matches!(error, RunnerError::Interrupted), "{error:?}");
    assert_eq!(program.events().last().map(String::as_str), Some("stop"));
}

#[test]
fn an_interruption_keeps_the_completed_runs_of_a_cell_with_their_service_peak() {
    // The warm-up and the first repetition complete; the second repetition is interrupted.
    let program = Scripted::with(vec![ok(OUTPUT), ok(OUTPUT), Reply::Interrupted]);
    let mut store = InMemoryStore::default();
    let error = run_with_http(
        &spec_with_service("cell"),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap_err();
    assert!(matches!(error, RunnerError::Interrupted), "{error:?}");
    let runs = store.list(&Filter::default()).unwrap();
    assert_eq!(runs.len(), 1, "{:?}", program.events());
    assert!(names(&store, runs[0].id).contains(&"service_peak_memory".to_string()));
}

#[test]
fn an_interruption_while_the_service_starts_stops_it() {
    let program = Scripted::default();
    let interrupted = || !program.events().is_empty();
    let mut runner = runner_with(&program, &NeverReady);
    runner.interrupted = &interrupted;
    let mut store = InMemoryStore::default();
    let error = runner
        .run(&spec_with_service("cell"), &mut store, &mut |_| {})
        .unwrap_err();
    assert!(matches!(error, RunnerError::Interrupted), "{error:?}");
    assert_eq!(program.events(), ["start srv a", "stop"]);
}

#[test]
fn an_interruption_before_an_attempt_runs_nothing() {
    let program = Scripted::default();
    let mut runner = runner(&program);
    runner.interrupted = &|| true;
    let mut store = InMemoryStore::default();
    let error = runner.run(&spec(""), &mut store, &mut |_| {}).unwrap_err();
    assert!(matches!(error, RunnerError::Interrupted), "{error:?}");
    assert!(program.calls.lock().unwrap().is_empty());
}

#[test]
fn the_tree_footprint_of_a_command_is_recorded_when_sequester_gives_it() {
    let program = Scripted::with(six_ok()).with_tree_footprint(5 << 20);
    let mut store = InMemoryStore::default();
    let recorded = run_all(&spec(""), &program, &mut store).unwrap();
    assert_eq!(
        observation(&store, recorded[0].id, "tree_peak_footprint"),
        Some(Value::Number {
            value: 5.0,
            unit: "MiB".into(),
            better: Direction::LowerIsBetter,
        })
    );
}

#[test]
fn the_tree_footprint_is_not_recorded_when_sequester_gives_none() {
    let program = Scripted::with(six_ok());
    let mut store = InMemoryStore::default();
    let recorded = run_all(&spec(""), &program, &mut store).unwrap();
    assert!(!names(&store, recorded[0].id).contains(&"tree_peak_footprint".to_string()));
}

#[test]
fn the_tree_footprint_is_recorded_on_macos_only_in_the_table() {
    let full = spec("");
    let here: Vec<&str> = RECORDED
        .iter()
        .filter(|r| r.name == "tree_peak_footprint")
        .map(|r| r.name)
        .collect();
    assert_eq!(here, ["tree_peak_footprint"]);
    let recorded_here = RECORDED
        .iter()
        .find(|r| r.name == "tree_peak_footprint")
        .unwrap()
        .recorded_by(&full);
    assert_eq!(recorded_here, cfg!(target_os = "macos"));
}

#[test]
fn the_table_of_recorded_observations_equals_what_a_full_run_records() {
    let text = format!(
        "http = {{ url = \"http://example.test/ready\" }}\n{SERVICE}lifetime = \"run\"\n{PREDICTOR}"
    );
    let program = Scripted::with(six_ok())
        .with_predictor("predict", vec![])
        .with_tree_footprint(5 << 20);
    let mut store = InMemoryStore::default();
    let recorded = run_with_http(&spec(&text), &program, &FixedHttp(200), &mut store).unwrap();
    let run = store.get(recorded[0].id).unwrap();
    let own: Vec<&Observation> = run
        .data
        .observations
        .iter()
        .filter(|o| o.name != "prompt_ms" && o.name != "estimate")
        .collect();
    assert_as_listed(own, &[CopiesRule::Without, CopiesRule::Both]);
}

#[test]
fn the_table_of_recorded_observations_equals_what_a_run_with_copies_records() {
    let program = Scripted::with(vec![ok(OUTPUT), ok(OUTPUT)]);
    let mut store = InMemoryStore::default();
    let recorded = run_all(&copies_spec(2, ""), &program, &mut store).unwrap();
    let run = store.get(recorded[0].id).unwrap();
    let own: Vec<&Observation> = run
        .data
        .observations
        .iter()
        .filter(|o| !o.name.starts_with("prompt_ms_"))
        .collect();
    assert_as_listed(own, &[CopiesRule::With, CopiesRule::Both]);
}

#[test]
fn every_listed_observation_has_a_unique_name_and_a_description() {
    let mut names: Vec<&str> = RECORDED.iter().map(|r| r.name).collect();
    names.sort_unstable();
    let before = names.len();
    names.dedup();
    assert_eq!(names.len(), before);
    assert!(RECORDED.iter().all(|r| !r.when.is_empty()));
}

#[test]
fn a_run_is_its_predictors_its_service_its_command_its_request_its_stop_and_its_record() {
    let text = format!(
        "[http]\nurl = \"http://example.test/v1\"\nmethod = \"POST\"\nbody = '{{{{\"m\": \"{{model}}\"}}}}'\n{SERVICE}lifetime = \"run\"\n{PREDICTOR}"
    );
    let program = Scripted::with(six_ok()).with_predictor("predict", vec![]);
    let http = LoggingHttp(program.events.clone());
    let events = program.events.clone();
    let mut store = InMemoryStore::default();
    runner_with(&program, &http)
        .run(&spec(&text), &mut store, &mut |line| {
            if line.contains("recorded as") {
                events.lock().unwrap().push("record".to_string());
            }
        })
        .unwrap();
    let events = program.events();
    let warmup = [
        "predict predict",
        "start srv a",
        "ready",
        "run",
        "request Post application/json {\"m\": \"a\"}",
        "stop",
    ];
    assert_eq!(&events[..6], warmup, "{events:?}");
    let mut recorded: Vec<&str> = warmup.to_vec();
    recorded.push("record");
    assert_eq!(&events[6..13], recorded, "{events:?}");
}

#[test]
fn a_prediction_is_paired_with_the_memory_of_the_service() {
    let program = Scripted::with(six_ok()).with_predictor("predict", vec![]);
    let mut store = InMemoryStore::default();
    let recorded = run_with_http(
        &predicted_spec(PREDICTOR),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap();
    assert!(recorded.iter().all(|run| run.completed));
    assert_eq!(
        observation(&store, recorded[0].id, "estimate"),
        Some(Value::Predicted {
            predicted: 2.0,
            measured: 3.0,
            unit: "MiB".into(),
        })
    );
    assert_eq!(
        observation(&store, recorded[0].id, "service_peak_memory"),
        Some(Value::Number {
            value: 3.0,
            unit: "MiB".into(),
            better: Direction::LowerIsBetter,
        })
    );
    let run = store.get(recorded[2].id).unwrap();
    assert_eq!(
        run.data
            .conditions
            .get("prediction.estimate")
            .map(String::as_str),
        Some("predict b"),
        "the predictor is a condition, with the grid values filled in"
    );
}

#[test]
fn a_prediction_is_paired_with_an_observation_the_command_prints() {
    let predictor = PREDICTOR
        .replace("service_peak_memory", "prompt_ms")
        .replace("MiB", "ms");
    let program = Scripted::with(six_ok()).with_predictor(
        "predict",
        (0..6).map(|_| ok(r#"{"total": 9000}"#)).collect(),
    );
    let mut store = InMemoryStore::default();
    let recorded = run_all(&spec(&predictor), &program, &mut store).unwrap();
    assert_eq!(
        observation(&store, recorded[0].id, "estimate"),
        Some(Value::Predicted {
            predicted: 9000.0,
            measured: 8944.0,
            unit: "ms".into(),
        })
    );
}

#[test]
fn a_predicted_number_is_converted_to_the_memory_unit_of_what_it_predicts() {
    let predictor = PREDICTOR.replace("unit = \"MiB\"", "unit = \"GiB\"");
    let program = Scripted::with(six_ok())
        .with_predictor("predict", (0..6).map(|_| ok(r#"{"total": 0.5}"#)).collect());
    let mut store = InMemoryStore::default();
    let recorded = run_with_http(
        &predicted_spec(&predictor),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap();
    assert_eq!(
        observation(&store, recorded[0].id, "estimate"),
        Some(Value::Predicted {
            predicted: 512.0,
            measured: 3.0,
            unit: "MiB".into(),
        })
    );
}

#[test]
fn a_predictor_that_fails_fails_the_run_which_is_recorded_without_that_prediction() {
    let failures = [
        Reply::NotStarted,
        Reply::Finished {
            stdout: r#"{"total": 2}"#,
            code: Some(4),
            timed_out: false,
        },
        Reply::Finished {
            stdout: "",
            code: None,
            timed_out: true,
        },
        ok("about 2 MiB"),
        ok(r#"{"memory": 2}"#),
        ok(r#"{"total": "2"}"#),
    ];
    for failure in failures {
        let program = Scripted::with(six_ok())
            .with_predictor("predict", vec![ok(r#"{"total": 2}"#), failure]);
        let mut messages = Vec::new();
        let mut store = InMemoryStore::default();
        let recorded = runner_with(&program, &FixedHttp(200))
            .run(&predicted_spec(PREDICTOR), &mut store, &mut |line| {
                messages.push(line.to_string())
            })
            .unwrap();
        assert!(!recorded[0].completed, "{messages:?}");
        assert!(recorded[1].completed, "the next run has its own prediction");
        let names = names(&store, recorded[0].id);
        assert!(!names.contains(&"estimate".to_string()), "{names:?}");
        assert!(
            names.contains(&"service_peak_memory".to_string()),
            "what was measured is kept: {names:?}"
        );
        assert!(
            messages
                .iter()
                .any(|m| m.contains("predictor of 'estimate'")),
            "{messages:?}"
        );
    }
}

#[test]
fn an_interruption_while_a_predictor_runs_stops_the_spec() {
    let program = Scripted::default().with_predictor("predict", vec![Reply::Interrupted]);
    let mut store = InMemoryStore::default();
    let error = run_with_http(
        &predicted_spec(PREDICTOR),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap_err();
    assert!(matches!(error, RunnerError::Interrupted), "{error:?}");
    assert_eq!(program.events(), ["predict predict"]);
}

#[test]
fn a_prediction_of_a_run_that_was_not_measured_is_not_recorded() {
    let failed = Reply::Finished {
        stdout: "",
        code: Some(3),
        timed_out: false,
    };
    let replies = [ok(OUTPUT), failed]
        .into_iter()
        .chain((0..4).map(|_| ok(OUTPUT)))
        .collect();
    let program = Scripted::with(replies).with_predictor("predict", vec![]);
    let predictor = PREDICTOR
        .replace("service_peak_memory", "prompt_ms")
        .replace("MiB", "ms");
    let text = spec(&predictor);
    let mut store = InMemoryStore::default();
    let recorded = run_all(&text, &program, &mut store).unwrap();
    assert!(!recorded[0].completed);
    assert_eq!(
        names(&store, recorded[0].id),
        ["wall_time", "completed", "peak_memory"]
    );
}

#[test]
fn a_spec_without_a_command_runs_its_service_and_its_request() {
    let program = Scripted::default();
    let http = LoggingHttp(program.events.clone());
    let mut store = InMemoryStore::default();
    let recorded = runner_with(&program, &http)
        .run(&serviced_spec("run", ""), &mut store, &mut |_| {})
        .unwrap();
    assert_eq!(recorded.len(), 4);
    assert!(recorded.iter().all(|run| run.completed));
    assert_eq!(
        &program.events()[..4],
        [
            "start srv a",
            "ready",
            "request Post application/json hi a",
            "stop"
        ]
    );
    assert!(
        program.calls.lock().unwrap().is_empty(),
        "no command was started"
    );
    assert_eq!(
        names(&store, recorded[0].id),
        [
            "completed",
            "service_ready",
            "service_peak_memory",
            "service_peak_footprint",
            "http_first_byte",
            "http_total"
        ]
    );
    let run = store.get(recorded[0].id).unwrap();
    assert!(!run.data.conditions.contains_key("command"));
}

#[test]
fn a_spec_without_a_command_does_not_pass_when_its_request_fails() {
    let program = Scripted::default();
    let mut store = InMemoryStore::default();
    struct ReadyButRefused;
    impl HttpClient for ReadyButRefused {
        fn send(&self, request: &Request, _: Duration) -> io::Result<HttpReply> {
            let status = if request.method == Method::Get {
                200
            } else {
                503
            };
            Ok(HttpReply {
                status,
                first_byte: Duration::from_millis(1),
                total: Duration::from_millis(1),
            })
        }
    }
    let recorded = runner_with(&program, &ReadyButRefused)
        .run(&serviced_spec("cell", ""), &mut store, &mut |_| {})
        .unwrap();
    assert!(recorded.iter().all(|run| !run.completed));
}

#[test]
fn the_peak_memory_of_a_service_is_recorded_on_every_run_with_either_lifetime() {
    for lifetime in ["run", "cell"] {
        let program = Scripted::with(six_ok());
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(
            &spec_with_service(lifetime),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap();
        assert!(recorded.len() > 1, "{lifetime}");
        for run in &recorded {
            assert!(
                names(&store, run.id).contains(&"service_peak_memory".to_string()),
                "{lifetime}"
            );
        }
    }
}

#[test]
fn a_cell_service_gives_its_peak_to_the_runs_of_its_cell_after_it_stops() {
    let program = Scripted::with(six_ok());
    let mut store = InMemoryStore::default();
    let recorded = run_with_http(
        &spec_with_service("cell"),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap();
    let peaks: Vec<Value> = recorded
        .iter()
        .map(|run| observation(&store, run.id, "service_peak_memory").unwrap())
        .collect();
    assert!(peaks.windows(2).all(|pair| pair[0] == pair[1]), "{peaks:?}");
}

#[test]
fn the_peak_memory_of_a_service_that_never_came_up_is_recorded_with_a_run_lifetime() {
    let program = Scripted::default();
    let text = format!("{SERVICE}lifetime = \"run\"\n").replace("5m", "1ms");
    let mut store = InMemoryStore::default();
    let recorded = run_with_http(&spec(&text), &program, &NeverReady, &mut store).unwrap();
    assert!(recorded.iter().all(|run| !run.completed));
    assert_eq!(
        names(&store, recorded[0].id),
        ["completed", "service_peak_memory", "service_peak_footprint"]
    );
}

#[test]
fn a_service_that_gives_no_peak_memory_records_none_and_its_run_still_passes() {
    let services = std::iter::repeat_with(|| Svc::NoPeakMemory)
        .take(16)
        .collect();
    let program = Scripted::with(six_ok()).with_services(services);
    let mut store = InMemoryStore::default();
    let recorded = run_with_http(
        &spec_with_service("run"),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap();
    assert!(!recorded.is_empty());
    for run in &recorded {
        assert!(run.completed);
        let names = names(&store, run.id);
        assert!(
            !names.contains(&"service_peak_memory".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"service_peak_footprint".to_string()),
            "{names:?}"
        );
    }
}

#[test]
fn a_service_whose_memory_cannot_be_read_stops_the_spec() {
    let program = Scripted::with(six_ok()).with_services(vec![Svc::Unreadable]);
    let mut store = InMemoryStore::default();
    let error = run_with_http(
        &spec_with_service("run"),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap_err();
    assert!(
        matches!(error, RunnerError::ServiceNotStarted(_)),
        "{error:?}"
    );
    assert_eq!(program.events().last().map(String::as_str), Some("stop"));
}

#[test]
fn output_that_uses_a_prediction_name_is_a_failure() {
    let clash = r#"{"measurement":"x","observations":[{"name":"estimate","kind":"number","value":1,"unit":"MiB","better":"lower"}]}"#;
    let program = Scripted::with(vec![
        ok(OUTPUT),
        ok(clash),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
    ])
    .with_predictor("predict", vec![]);
    let mut store = InMemoryStore::default();
    let recorded = run_with_http(
        &predicted_spec(PREDICTOR),
        &program,
        &FixedHttp(200),
        &mut store,
    )
    .unwrap();
    assert!(!recorded[0].completed);
}

#[test]
fn a_prediction_the_runs_cannot_pair_is_refused_before_anything_runs() {
    let cases = [
        format!(
            "{SERVICE}lifetime = \"run\"\n{}",
            PREDICTOR.replace("name = \"estimate\"", "name = \"wall_time\"")
        ),
        format!(
            "{SERVICE}lifetime = \"run\"\n{}",
            PREDICTOR.replace("of = \"service_peak_memory\"", "of = \"completed\"")
        ),
        format!(
            "{SERVICE}lifetime = \"run\"\n{}",
            PREDICTOR
                .replace("of = \"service_peak_memory\"", "of = \"http_total\"")
                .replace("MiB", "ms")
        ),
        format!(
            "{SERVICE}lifetime = \"run\"\n{}",
            PREDICTOR.replace("unit = \"MiB\"", "unit = \"ms\"")
        ),
    ];
    for text in cases {
        let spec = spec(&text);
        assert!(
            matches!(check(&spec), Err(SpecError::Invalid(_))),
            "{text} should be refused"
        );
        let program = Scripted::default();
        let error = run_with_http(
            &spec,
            &program,
            &FixedHttp(200),
            &mut InMemoryStore::default(),
        )
        .unwrap_err();
        assert!(matches!(error, RunnerError::Spec(_)), "{error:?}");
        assert!(program.events().is_empty(), "{text}: something ran");
    }
    let printed = PREDICTOR.replace("service_peak_memory", "prompt_ms");
    assert!(matches!(
        check(&serviced_spec("run", &printed)),
        Err(SpecError::Invalid(_))
    ));
    assert!(check(&serviced_spec("run", PREDICTOR)).is_ok());
}

#[test]
fn an_observation_the_command_prints_in_a_unit_the_prediction_cannot_take_stops_the_spec() {
    let predictor = PREDICTOR.replace("service_peak_memory", "prompt_ms");
    let spec = spec(&predictor);
    assert!(
        check(&spec).is_ok(),
        "the command's unit is known only when it prints"
    );
    let program = Scripted::with(six_ok()).with_predictor("predict", vec![]);
    let error = run_all(&spec, &program, &mut InMemoryStore::default()).unwrap_err();
    assert!(
        matches!(&error, RunnerError::Spec(SpecError::Invalid(detail)) if detail.contains("prompt_ms")),
        "{error:?}"
    );
}

#[test]
fn every_listed_observation_is_recorded_by_a_full_spec() {
    let text =
        format!("http = {{ url = \"http://example.test/ready\" }}\n{SERVICE}lifetime = \"run\"\n");
    let full = spec(&text);
    let copied = copies_spec(2, "");
    for entry in RECORDED {
        let (without, with) = match entry.copies {
            CopiesRule::Both => (true, true),
            CopiesRule::Without => (true, false),
            CopiesRule::With => (false, true),
        };
        assert_eq!((entry.in_spec)(&full), without, "{}", entry.name);
        assert_eq!((entry.in_spec)(&copied), with, "{}", entry.name);
    }
    let here: Vec<&str> = RECORDED
        .iter()
        .filter(|r| r.copies != CopiesRule::With && !r.recorded_by(&full))
        .map(|r| r.name)
        .collect();
    let expected: &[&str] = if cfg!(target_os = "macos") {
        &[]
    } else {
        &["tree_peak_footprint", "service_peak_footprint"]
    };
    assert_eq!(here, expected, "only the footprint depends on the system");
    let plain = spec("");
    let in_plain: Vec<&str> = RECORDED
        .iter()
        .filter(|r| r.recorded_by(&plain))
        .map(|r| r.name)
        .collect();
    let expected_plain: &[&str] = if cfg!(target_os = "macos") {
        &[
            "wall_time",
            "peak_memory",
            "tree_peak_footprint",
            "completed",
        ]
    } else {
        &["wall_time", "peak_memory", "completed"]
    };
    assert_eq!(in_plain, expected_plain);
}

#[test]
fn the_footprint_of_a_service_is_recorded_with_a_run_lifetime_when_the_port_gives_it() {
    for (lifetime, services, expected) in [
        ("run", vec![], true),
        ("cell", vec![], true),
        ("run", vec![Svc::NoFootprint; 6], false),
    ] {
        let program = Scripted::with(six_ok()).with_services(services);
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(
            &spec_with_service(lifetime),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap();
        let footprint = observation(&store, recorded[0].id, "service_peak_footprint");
        if expected {
            assert_eq!(
                footprint,
                Some(Value::Number {
                    value: 5.0,
                    unit: "MiB".into(),
                    better: Direction::LowerIsBetter,
                })
            );
            assert!(observation(&store, recorded[0].id, "service_peak_memory").is_some());
        } else {
            assert_eq!(footprint, None, "{lifetime}");
        }
    }
}

#[test]
fn a_prediction_of_the_footprint_is_refused_where_it_is_not_recorded() {
    let predictor = PREDICTOR.replace("service_peak_memory", "service_peak_footprint");
    let result = check(&predicted_spec(&predictor));
    if cfg!(target_os = "macos") {
        assert!(result.is_ok(), "{result:?}");
        let program = Scripted::with(six_ok()).with_predictor("predict", vec![]);
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(
            &predicted_spec(&predictor),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap();
        assert_eq!(
            observation(&store, recorded[0].id, "estimate"),
            Some(Value::Predicted {
                predicted: 2.0,
                measured: 5.0,
                unit: "MiB".into(),
            })
        );
    } else {
        assert!(
            matches!(&result, Err(SpecError::Invalid(detail)) if detail.contains("service_peak_footprint")),
            "{result:?}"
        );
    }
    let cell = spec(&format!("{SERVICE}lifetime = \"cell\"\n{predictor}"));
    assert_eq!(check(&cell).is_ok(), cfg!(target_os = "macos"));
}

struct Scratch(tempfile::TempDir);

impl std::ops::Deref for Scratch {
    type Target = std::path::Path;
    fn deref(&self) -> &Self::Target {
        self.0.path()
    }
}

fn scratch(name: &str) -> Scratch {
    Scratch(
        tempfile::Builder::new()
            .prefix(&format!("ledgerbook-runner-{name}-"))
            .tempdir()
            .unwrap(),
    )
}

fn body_file_spec(dir: &std::path::Path) -> Spec {
    spec(&format!(
        "[http]\nurl = \"http://example.test/v1\"\nmethod = \"POST\"\nbody_file = '{}'\n",
        dir.join("body-{model}.json").display()
    ))
}

#[test]
fn a_body_file_is_read_with_its_placeholders_filled_in_and_its_path_recorded() {
    let dir = scratch("body-file");
    std::fs::write(dir.join("body-a.json"), "{\"prompt\": \"aaa\"}").unwrap();
    std::fs::write(dir.join("body-b.json"), [0xff, 0x00, 0x62]).unwrap();
    let program = Scripted::with(six_ok());
    let http = LoggingHttp(program.events.clone());
    let mut store = InMemoryStore::default();
    let recorded = runner_with(&program, &http)
        .run(&body_file_spec(&dir), &mut store, &mut |_| {})
        .unwrap();
    assert!(recorded.iter().all(|run| run.completed));
    let events = program.events();
    assert!(
        events.contains(&"request Post application/json {\"prompt\": \"aaa\"}".to_string()),
        "{events:?}"
    );
    assert!(
        events.contains(&format!(
            "request Post application/json {}",
            String::from_utf8_lossy(&[0xff, 0x00, 0x62])
        )),
        "the bytes are sent as they are: {events:?}"
    );
    let run = store.get(recorded[2].id).unwrap();
    let path = dir.join("body-b.json").display().to_string();
    assert_eq!(
        run.data.conditions.get("http_body_file"),
        Some(&path),
        "the path, with the grid values filled in, is a condition"
    );
    assert!(
        !format!("{:?}", run.data).contains("aaa"),
        "the contents are never recorded"
    );
}

#[test]
fn a_missing_or_oversized_body_file_fails_the_run_and_says_why() {
    let dir = scratch("body-file-bad");
    std::fs::File::create(dir.join("body-b.json"))
        .unwrap()
        .set_len(MAX_BODY_FILE + 1)
        .unwrap();
    let program = Scripted::with(six_ok());
    let mut messages = Vec::new();
    let mut store = InMemoryStore::default();
    let recorded = runner_with(&program, &NoHttp)
        .run(&body_file_spec(&dir), &mut store, &mut |line| {
            messages.push(line.to_string())
        })
        .unwrap();
    assert!(recorded.iter().all(|run| !run.completed), "{messages:?}");
    assert!(
        messages[1].contains("body-a.json") && messages[1].contains("could not be read"),
        "{messages:?}"
    );
    assert!(
        messages[4].contains("body-b.json") && messages[4].contains("larger than the limit"),
        "{messages:?}"
    );
    let names = names(&store, recorded[0].id);
    assert_eq!(names, ["wall_time", "completed", "peak_memory"]);
    assert!(store
        .get(recorded[0].id)
        .unwrap()
        .data
        .conditions
        .contains_key("http_body_file"));
}

#[test]
fn a_body_file_of_exactly_the_limit_is_sent() {
    let dir = scratch("body-file-limit");
    for model in ["a", "b"] {
        std::fs::File::create(dir.join(format!("body-{model}.json")))
            .unwrap()
            .set_len(MAX_BODY_FILE)
            .unwrap();
    }
    let program = Scripted::with(six_ok());
    let mut store = InMemoryStore::default();
    let recorded = runner_with(&program, &FixedHttp(200))
        .run(&body_file_spec(&dir), &mut store, &mut |_| {})
        .unwrap();
    assert!(recorded.iter().all(|run| run.completed));
}

#[test]
fn cell_service_mid_cell_crash_marks_remaining_repeats_not_completed_without_running_command() {
    let parsed = Spec::parse(
        r#"
        spec = 1
        measurement = "m"
        command = ["bench"]
        timeout = "5s"
        warmup = 1
        repeat = 3
        [service]
        command = ["srv"]
        ready = "http://127.0.0.1/ready"
        ready_timeout = "5s"
        lifetime = "cell"
        "#,
    )
    .unwrap();
    let program =
        Scripted::with(vec![ok(OUTPUT), ok(OUTPUT)]).with_services(vec![Svc::ExitsAfter {
            after: 3,
            code: Some(9),
        }]);
    let mut store = InMemoryStore::default();
    let mut progress = Vec::new();
    let recorded = runner_with(&program, &FixedHttp(200))
        .run(&parsed, &mut store, &mut |line| {
            progress.push(line.to_string())
        })
        .unwrap();
    assert_eq!(program.calls.lock().unwrap().len(), 2);
    assert_eq!(
        recorded.iter().map(|r| r.completed).collect::<Vec<_>>(),
        [true, false, false]
    );
    assert_eq!(
        progress
            .iter()
            .filter(|m| m.contains("exited with code 9 while running"))
            .count(),
        2,
        "{progress:?}"
    );
}

#[test]
fn service_readiness_failure_reports_last_probe_and_stderr_tail() {
    let parsed = Spec::parse(
        r#"
        spec = 1
        measurement = "m"
        command = ["bench"]
        timeout = "5s"
        repeat = 1
        [service]
        command = ["srv"]
        ready = "http://127.0.0.1/ready"
        ready_timeout = "10ms"
        "#,
    )
    .unwrap();

    let exited_program = Scripted::default().with_services(vec![Svc::ExitsWithTail {
        code: Some(1),
        tail: b"fatal: address already in use\n",
    }]);
    let mut store = InMemoryStore::default();
    let mut progress = Vec::new();
    let recorded = runner_with(&exited_program, &FixedHttp(503))
        .run(&parsed, &mut store, &mut |line| {
            progress.push(line.to_string())
        })
        .unwrap();
    assert_eq!(recorded.len(), 1);
    assert!(!recorded[0].completed);
    let joined = progress.join("\n");
    assert!(joined.contains("starting service"), "{joined}");
    assert!(joined.contains("exited with code 1"), "{joined}");
    assert!(joined.contains("address already in use"), "{joined}");

    let not_ready_program =
        Scripted::default().with_services(vec![Svc::UpWithTail(b"loading weights...\n")]);
    let mut store = InMemoryStore::default();
    let mut progress = Vec::new();
    let recorded = runner_with(&not_ready_program, &FixedHttp(503))
        .run(&parsed, &mut store, &mut |line| {
            progress.push(line.to_string())
        })
        .unwrap();
    assert_eq!(recorded.len(), 1);
    assert!(!recorded[0].completed);
    let joined = progress.join("\n");
    assert!(joined.contains("HTTP 503"), "{joined}");
    assert!(joined.contains("loading weights..."), "{joined}");
}

#[test]
fn progress_reports_setup_service_group_name_and_warmup_failure() {
    let parsed = Spec::parse(
        r#"
        spec = 1
        measurement = "m"
        setup = ["prep"]
        command = ["bench", "{model}"]
        timeout = "5s"
        warmup = 1
        repeat = 1
        [service]
        command = ["srv"]
        ready = "http://127.0.0.1/ready"
        ready_timeout = "5s"
        [grid]
        model = ["alpha"]
        "#,
    )
    .unwrap();
    let program = Scripted::with(vec![
        ok(""), // setup
        Reply::Finished {
            stdout: "",
            code: Some(2),
            timed_out: false,
        }, // warmup fails
        ok(OUTPUT), // repeat 1 succeeds
    ]);
    let mut store = InMemoryStore::default();
    let mut progress = Vec::new();
    let recorded = runner_with(&program, &FixedHttp(200))
        .run(&parsed, &mut store, &mut |line| {
            progress.push(line.to_string())
        })
        .unwrap();
    assert_eq!(recorded.len(), 1);
    assert!(
        progress.iter().any(|l| l.contains("running setup")),
        "{progress:?}"
    );
    assert!(
        progress
            .iter()
            .any(|l| l.contains("cell 1/1 (alpha): starting service")),
        "{progress:?}"
    );
    assert!(
        progress
            .iter()
            .any(|l| l.contains("cell 1/1 (alpha): service ready in")),
        "{progress:?}"
    );
    assert!(
        progress
            .iter()
            .any(|l| l.contains("warm-up 1/1: not completed")),
        "{progress:?}"
    );
}
