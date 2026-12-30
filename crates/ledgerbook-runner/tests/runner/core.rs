use std::cell::Cell as StdCell;
use std::io;
use std::time::Duration;

use ledgerbook::domain::{Direction, RunId, Value};
use ledgerbook::store::Filter;
use ledgerbook_runner::{HttpClient, HttpReply, Request, RunnerError};
use ledgerbook_spec::{Spec, SpecError};
use ledgerbook_testkit::InMemoryStore;

use crate::helpers::{ok, run_all, runner, runner_with, spec, FixedHttp, Reply, Scripted, OUTPUT};

#[test]
fn each_cell_runs_its_warmup_then_its_repeats_and_only_the_repeats_are_recorded() {
    let program = Scripted::with(vec![
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
    ]);
    let mut store = InMemoryStore::default();
    let recorded = run_all(&spec(""), &program, &mut store).unwrap();
    assert_eq!(program.calls.lock().unwrap().len(), 6);
    assert_eq!(recorded.len(), 4);
    assert_eq!(store.list(&Filter::default()).unwrap().len(), 4);
    assert!(recorded.iter().all(|run| run.completed));
    assert_eq!(
        recorded.iter().map(|run| run.cell).collect::<Vec<_>>(),
        [1, 1, 2, 2]
    );
}

#[test]
fn only_the_named_cell_runs_and_it_keeps_its_grid_position() {
    let parsed = spec("");
    let group = parsed
        .group_for(&parsed.cells().unwrap()[1])
        .unwrap()
        .unwrap();
    let program = Scripted::with(vec![ok(OUTPUT), ok(OUTPUT), ok(OUTPUT)]);
    let mut store = InMemoryStore::default();
    let recorded = runner(&program)
        .run_cells(&parsed, &[group], &mut store, &mut |_| {})
        .unwrap();
    assert_eq!(
        program.calls.lock().unwrap().len(),
        3,
        "one warm-up, two repeats"
    );
    assert_eq!(
        recorded.iter().map(|run| run.cell).collect::<Vec<_>>(),
        [2, 2]
    );
    assert_eq!(store.list(&Filter::default()).unwrap().len(), 2);
}

#[test]
fn a_name_no_cell_has_runs_nothing() {
    let program = Scripted::with(vec![]);
    let mut store = InMemoryStore::default();
    let refused =
        runner(&program).run_cells(&spec(""), &["nope".to_string()], &mut store, &mut |_| {});
    assert!(matches!(
        refused,
        Err(RunnerError::Spec(SpecError::NoSuchCell(..)))
    ));
    assert!(program.calls.lock().unwrap().is_empty());
    assert!(store.list(&Filter::default()).unwrap().is_empty());
}

#[test]
fn the_time_limit_is_passed_to_every_start() {
    let program = Scripted::with(vec![
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
    ]);
    run_all(&spec(""), &program, &mut InMemoryStore::default()).unwrap();
    assert!(program
        .calls
        .lock()
        .unwrap()
        .iter()
        .all(|(_, limit)| *limit == Some(Duration::from_secs(600))));
}

#[test]
fn a_run_keeps_the_output_observations_and_adds_its_own() {
    let program = Scripted::with(vec![
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
    ]);
    let mut store = InMemoryStore::default();
    run_all(&spec(""), &program, &mut store).unwrap();
    let run = store.get(RunId(1)).unwrap();
    let names: Vec<&str> = run
        .data
        .observations
        .iter()
        .map(|o| o.name.as_str())
        .collect();
    assert_eq!(
        names,
        ["prompt_ms", "wall_time", "completed", "peak_memory"]
    );
    assert_eq!(
        run.data.observations[3].value,
        Value::Number {
            value: 2.0,
            unit: "MiB".into(),
            better: Direction::LowerIsBetter,
        }
    );
    assert_eq!(run.data.observations[2].value, Value::Flag(true));
    assert_eq!(
        run.data.observations[1].value,
        Value::Number {
            value: 250.0,
            unit: "ms".into(),
            better: Direction::LowerIsBetter,
        }
    );
}

#[test]
fn a_failed_run_is_recorded_as_not_completed_with_its_time() {
    let program = Scripted::with(vec![
        ok(OUTPUT),
        Reply::Finished {
            stdout: "",
            code: Some(3),
            timed_out: false,
        },
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
    ]);
    let mut store = InMemoryStore::default();
    let recorded = run_all(&spec(""), &program, &mut store).unwrap();
    assert!(!recorded[0].completed);
    let run = store.get(recorded[0].id).unwrap();
    let names: Vec<&str> = run
        .data
        .observations
        .iter()
        .map(|o| o.name.as_str())
        .collect();
    assert_eq!(names, ["wall_time", "completed", "peak_memory"]);
    assert_eq!(run.data.observations[1].value, Value::Flag(false));
}

#[test]
fn a_run_stopped_at_its_time_limit_is_a_failure() {
    let program = Scripted::with(vec![
        ok(OUTPUT),
        Reply::Finished {
            stdout: "",
            code: None,
            timed_out: true,
        },
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
    ]);
    let recorded = run_all(&spec(""), &program, &mut InMemoryStore::default()).unwrap();
    assert!(!recorded[0].completed);
}

#[test]
fn output_that_is_not_a_run_is_a_failure_and_says_so_on_progress() {
    let program = Scripted::with(vec![
        ok(OUTPUT),
        ok("took 8944 ms"),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
    ]);
    let mut messages = Vec::new();
    let mut store = InMemoryStore::default();
    let recorded = runner(&program)
        .run(&spec(""), &mut store, &mut |line| {
            messages.push(line.to_string())
        })
        .unwrap();
    assert!(!recorded[0].completed);
    assert_eq!(messages.len(), 6);
    assert!(messages[1].contains("not completed"), "{messages:?}");
}

#[test]
fn output_that_uses_a_runner_name_is_a_failure() {
    let clash =
        r#"{"measurement":"x","observations":[{"name":"completed","kind":"flag","value":true}]}"#;
    let program = Scripted::with(vec![
        ok(OUTPUT),
        ok(clash),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
    ]);
    let recorded = run_all(&spec(""), &program, &mut InMemoryStore::default()).unwrap();
    assert!(!recorded[0].completed);
}

#[test]
fn spec_settings_and_identity_are_recorded_with_each_run() {
    let program = Scripted::with(vec![
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
    ]);
    let mut store = InMemoryStore::default();
    let recorded = run_all(&spec("group = \"{model}\""), &program, &mut store).unwrap();
    let run = store.get(recorded[2].id).unwrap();
    assert_eq!(run.data.measurement, "cold-load");
    assert_eq!(run.data.group.as_deref(), Some("b"));
    assert_eq!(run.data.recorded_at_ms, 1_000);
    let conditions = &run.data.conditions;
    assert_eq!(conditions.get("cache").map(String::as_str), Some("cold"));
    assert_eq!(conditions.get("model").map(String::as_str), Some("b"));
    assert_eq!(conditions.get("engine").map(String::as_str), Some("llama"));
    assert_eq!(conditions.get("os").map(String::as_str), Some("test"));
    assert_eq!(
        conditions.get("spec_sha256").map(String::as_str),
        Some("abc123")
    );
    assert_eq!(
        conditions.get("spec_version").map(String::as_str),
        Some("1")
    );
    assert_eq!(
        conditions.get("command").map(String::as_str),
        Some("bench b")
    );
}

#[test]
fn a_command_that_cannot_start_stops_the_spec_and_keeps_the_runs_before_it() {
    // Cell 1: warm-up and two runs. Cell 2: its warm-up cannot start.
    let program = Scripted::with(vec![ok(OUTPUT), ok(OUTPUT), ok(OUTPUT), Reply::NotStarted]);
    let mut store = InMemoryStore::default();
    let error = run_all(&spec(""), &program, &mut store).unwrap_err();
    assert!(matches!(error, RunnerError::NotStarted(_)), "{error:?}");
    assert_eq!(store.list(&Filter::default()).unwrap().len(), 2);
}

#[test]
fn a_group_that_is_not_a_name_is_refused_before_anything_runs() {
    let program = Scripted::default();
    let bad = spec("group = \"{model} x\"");
    let error = run_all(&bad, &program, &mut InMemoryStore::default()).unwrap_err();
    assert!(matches!(error, RunnerError::Spec(_)), "{error:?}");
    assert!(program.calls.lock().unwrap().is_empty());
}

fn http_spec() -> Spec {
    spec("http = { url = \"http://example.test/ready\" }")
}

#[test]
fn a_passing_run_with_a_url_records_the_request_times() {
    let program = Scripted::with(vec![
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
    ]);
    let mut store = InMemoryStore::default();
    let http = FixedHttp(200);
    let recorded = runner_with(&program, &http)
        .run(&http_spec(), &mut store, &mut |_| {})
        .unwrap();
    assert!(recorded.iter().all(|run| run.completed));
    let run = store.get(recorded[0].id).unwrap();
    let names: Vec<&str> = run
        .data
        .observations
        .iter()
        .map(|o| o.name.as_str())
        .collect();
    assert!(
        names.contains(&"http_first_byte") && names.contains(&"http_total"),
        "{names:?}"
    );
}

#[test]
fn a_status_outside_2xx_is_not_a_pass() {
    let program = Scripted::with(vec![
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
    ]);
    let mut store = InMemoryStore::default();
    let http = FixedHttp(500);
    let recorded = runner_with(&program, &http)
        .run(&http_spec(), &mut store, &mut |_| {})
        .unwrap();
    assert!(recorded.iter().all(|run| !run.completed));
    let run = store.get(recorded[0].id).unwrap();
    assert!(run.data.observations.iter().all(|o| o.name != "http_total"));
}

#[test]
fn a_request_is_made_only_after_a_command_that_passes() {
    struct Counting(StdCell<u32>);
    impl HttpClient for Counting {
        fn send(&self, _: &Request, _: Duration) -> io::Result<HttpReply> {
            self.0.set(self.0.get() + 1);
            Ok(HttpReply {
                status: 200,
                first_byte: Duration::from_millis(1),
                total: Duration::from_millis(2),
            })
        }
    }
    // Six attempts: each of the two cells has one warm-up and two runs. The second fails.
    let program = Scripted::with(vec![
        ok(OUTPUT),
        Reply::Finished {
            stdout: "",
            code: Some(3),
            timed_out: false,
        },
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(OUTPUT),
    ]);
    let http = Counting(StdCell::new(0));
    let mut store = InMemoryStore::default();
    runner_with(&program, &http)
        .run(&http_spec(), &mut store, &mut |_| {})
        .unwrap();
    assert_eq!(http.0.get(), 5, "five attempts passed, so five requests");
}

#[test]
fn an_interrupted_http_request_stops_the_spec_without_recording_a_failed_run() {
    struct InterruptingHttp;
    impl HttpClient for InterruptingHttp {
        fn send(&self, _: &Request, _: Duration) -> io::Result<HttpReply> {
            unreachable!("runner should call send_interruptible")
        }

        fn send_interruptible(
            &self,
            _: &Request,
            _: Duration,
            _: &dyn Fn() -> bool,
        ) -> io::Result<HttpReply> {
            Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"))
        }
    }

    let spec = Spec::parse(
        r#"
        spec = 1
        measurement = "m"
        command = ["true"]
        output = "none"
        repeat = 2
        timeout = "5s"
        [http]
        url = "http://127.0.0.1:1/work"
        "#,
    )
    .unwrap();
    let program = Scripted::with(vec![ok("")]);
    let http = InterruptingHttp;
    let runner = runner_with(&program, &http);
    let mut store = InMemoryStore::default();
    let result = runner.run(&spec, &mut store, &mut |_| {});
    assert!(matches!(result, Err(RunnerError::Interrupted)));
    assert!(store.list(&Filter::default()).unwrap().is_empty());
}

#[test]
fn body_file_is_cached_across_repeats_of_a_cell() {
    struct DeletingAfterFirstHttp {
        path: std::path::PathBuf,
        calls: StdCell<usize>,
    }

    impl HttpClient for DeletingAfterFirstHttp {
        fn send(&self, request: &Request, _: Duration) -> io::Result<HttpReply> {
            assert_eq!(request.body.as_ref().unwrap().bytes, b"payload-bytes");
            let count = self.calls.get() + 1;
            self.calls.set(count);
            if count == 1 {
                std::fs::remove_file(&self.path).unwrap();
            }
            Ok(HttpReply {
                status: 200,
                first_byte: Duration::from_millis(1),
                total: Duration::from_millis(2),
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let body_path = dir.path().join("body.json");
    std::fs::write(&body_path, b"payload-bytes").unwrap();
    let parsed = Spec::parse(&format!(
        r#"
        spec = 1
        measurement = "m"
        command = ["bench"]
        output = "none"
        timeout = "5s"
        repeat = 2
        [http]
        url = "http://127.0.0.1/work"
        method = "POST"
        body_file = "{}"
        "#,
        body_path.display()
    ))
    .unwrap();
    let program = Scripted::with(vec![ok(""), ok("")]);
    let http = DeletingAfterFirstHttp {
        path: body_path,
        calls: StdCell::new(0),
    };
    let mut store = InMemoryStore::default();
    let recorded = runner_with(&program, &http)
        .run(&parsed, &mut store, &mut |_| {})
        .unwrap();
    assert_eq!(recorded.len(), 2);
    assert!(recorded.iter().all(|r| r.completed));
    assert_eq!(http.calls.get(), 2);
}
