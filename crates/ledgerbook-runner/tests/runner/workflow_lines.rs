use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ledgerbook::domain::{RunId, Value};
use ledgerbook::store::Filter;
use ledgerbook::workflow::{run_order, Order};
use ledgerbook_runner::{RecordedRun, RunnerError, RECORDED};
use ledgerbook_spec::{Spec, MAX_LINES, MAX_LINE_BYTES};
use ledgerbook_testkit::InMemoryStore;
use sequester::{Execution, Program, Service, Start};

use crate::helpers::{
    names, ok, run_all, runner, runner_with, words, FakeService, FixedHttp, NoHttp, Reply,
    Scripted, Svc, FOOTPRINT_BYTES, OUTPUT, SERVICE_BYTES,
};

fn workflow(extra: &str) -> Spec {
    Spec::parse(&format!(
        "spec = 1\nmeasurement = \"build\"\ncommand = [\"bench\", \"{{model}}\"]\ntimeout = \"10m\"\nrepeat = 2\n{extra}\n[grid]\nmodel = [\"a\", \"b\"]\n"
    ))
    .expect("a valid spec")
}

fn took_ms(millis: u64) -> Reply {
    Reply::Took {
        stdout: OUTPUT.to_string(),
        millis,
    }
}

fn programs(program: &Scripted) -> Vec<String> {
    program
        .calls
        .lock()
        .unwrap()
        .iter()
        .map(|(words, _)| words.join(" "))
        .collect()
}

fn wall_times(store: &InMemoryStore) -> Vec<f64> {
    store
        .list(&Filter::default())
        .unwrap()
        .iter()
        .map(|run| {
            run.data
                .observations
                .iter()
                .find_map(|o| match (&o.name[..], &o.value) {
                    ("wall_time", Value::Number { value, .. }) => Some(*value),
                    _ => None,
                })
                .unwrap()
        })
        .collect()
}

#[test]
fn prepare_and_cleanup_run_around_every_run_and_are_not_timed() {
    let program = Scripted::with(
        (0..4)
            .flat_map(|_| [took_ms(9_000), took_ms(250), took_ms(7_000)])
            .collect(),
    );
    let mut store = InMemoryStore::default();
    let spec = workflow("prepare = [\"fresh\", \"{model}\"]\ncleanup = [\"tidy\"]");
    run_all(&spec, &program, &mut store).unwrap();
    assert_eq!(
        programs(&program)[..3],
        ["fresh a", "bench a", "tidy"],
        "prepare, the command, cleanup"
    );
    assert_eq!(wall_times(&store), [250.0; 4], "only the command is timed");
}

#[test]
fn a_prepare_that_fails_skips_the_command_and_a_cleanup_that_fails_fails_the_run() {
    let failed = Reply::Finished {
        stdout: "",
        code: Some(3),
        timed_out: false,
    };
    let program = Scripted::with(vec![
        failed.clone(),
        ok(""),
        ok(OUTPUT),
        ok(OUTPUT),
        failed,
        ok(OUTPUT),
        ok(OUTPUT),
        ok(""),
        ok(OUTPUT),
        ok(OUTPUT),
        ok(""),
    ]);
    let mut store = InMemoryStore::default();
    let spec = workflow("prepare = [\"fresh\"]\ncleanup = [\"tidy\"]");
    let recorded = run_all(&spec, &program, &mut store).unwrap();
    assert_eq!(
        recorded.iter().map(|r| r.completed).collect::<Vec<_>>(),
        [false, false, true, true]
    );
    assert_eq!(
        programs(&program)[..2],
        ["fresh", "tidy"],
        "the command did not run after a failed prepare; the cleanup did"
    );
}

#[test]
fn setup_runs_once_and_one_that_fails_records_nothing() {
    let program = Scripted::with((0..5).map(|_| ok(OUTPUT)).collect());
    let mut store = InMemoryStore::default();
    run_all(&workflow("setup = [\"warm\"]"), &program, &mut store).unwrap();
    let calls = programs(&program);
    assert_eq!(calls[0], "warm");
    assert_eq!(calls.iter().filter(|c| *c == "warm").count(), 1);

    let failing = Scripted::with(vec![Reply::Finished {
        stdout: "",
        code: Some(1),
        timed_out: false,
    }]);
    let mut empty = InMemoryStore::default();
    let error = run_all(&workflow("setup = [\"warm\"]"), &failing, &mut empty).unwrap_err();
    assert!(matches!(error, RunnerError::SetupFailed(_)), "{error}");
    assert!(empty.list(&Filter::default()).unwrap().is_empty());
}

#[test]
fn interleaved_runs_go_round_by_round_and_record_their_order_and_batch() {
    let program = Scripted::with((0..4).map(|_| ok(OUTPUT)).collect());
    let mut store = InMemoryStore::default();
    run_all(&workflow("order = \"interleaved\""), &program, &mut store).unwrap();
    assert_eq!(
        programs(&program),
        ["bench a", "bench b", "bench a", "bench b"]
    );
    let run = store.get(RunId(1)).unwrap();
    assert_eq!(
        run.data.conditions.get("order").map(String::as_str),
        Some("interleaved")
    );
    assert_eq!(
        run.data.conditions.get("batch").map(String::as_str),
        Some("b1")
    );
    assert_eq!(run.data.conditions.get("order_seed"), None);
}

#[test]
fn shuffled_runs_use_the_spec_seed_or_the_runners_and_record_it() {
    let program = Scripted::with((0..4).map(|_| ok(OUTPUT)).collect());
    let mut store = InMemoryStore::default();
    run_all(
        &workflow("order = \"shuffled\"\nseed = 42"),
        &program,
        &mut store,
    )
    .unwrap();
    let run = store.get(RunId(1)).unwrap();
    assert_eq!(
        run.data.conditions.get("order_seed").map(String::as_str),
        Some("42")
    );
    let expected: Vec<String> = run_order(2, 2, Order::Shuffled { seed: 42 })
        .iter()
        .map(|(cell, _)| format!("bench {}", ["a", "b"][*cell]))
        .collect();
    assert_eq!(programs(&program), expected);

    let unseeded = Scripted::with((0..4).map(|_| ok(OUTPUT)).collect());
    let mut store = InMemoryStore::default();
    run_all(&workflow("order = \"shuffled\""), &unseeded, &mut store).unwrap();
    let run = store.get(RunId(1)).unwrap();
    assert_eq!(
        run.data.conditions.get("order_seed").map(String::as_str),
        Some("1"),
        "the runner's seed"
    );
}

#[test]
fn the_variables_reach_the_command_and_its_steps_and_a_cell_has_its_own_command() {
    let program = Scripted::with((0..6).map(|_| ok(OUTPUT)).collect());
    let mut store = InMemoryStore::default();
    let spec = Spec::parse(
        "spec = 1\nmeasurement = \"m\"\ncommand = [\"bench\"]\ntimeout = \"1m\"\nrepeat = 1\nprepare = [\"fresh\"]\nenv = { MODE = \"{cell}\" }\n[[cell]]\nname = \"docker\"\ncommand = [\"docker-run\"]\nenv = { EXTRA = \"1\" }\nconditions = { place = \"vm\" }\n[[cell]]\nname = \"host\"\n",
    )
    .unwrap();
    run_all(&spec, &program, &mut store).unwrap();
    assert_eq!(
        programs(&program),
        ["fresh", "docker-run", "fresh", "bench"]
    );
    let envs = program.envs.lock().unwrap().clone();
    assert_eq!(
        envs[1],
        [
            ("EXTRA".to_string(), "1".to_string()),
            ("MODE".to_string(), "docker".to_string())
        ]
    );
    assert_eq!(envs[0], envs[1], "prepare has the same variables");
    assert_eq!(envs[3], [("MODE".to_string(), "host".to_string())]);
    let runs = store.list(&Filter::default()).unwrap();
    assert_eq!(runs[0].data.group.as_deref(), Some("docker"));
    assert_eq!(
        runs[0].data.conditions.get("place").map(String::as_str),
        Some("vm")
    );
    assert_eq!(runs[1].data.group.as_deref(), Some("host"));
}

#[test]
fn conditions_are_read_at_the_start_from_commands_and_files() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("runner.bin"), b"abc").unwrap();
    let program = Scripted::with(
        std::iter::once(ok("6.12\n"))
            .chain((0..4).map(|_| ok(OUTPUT)))
            .collect(),
    );
    let mut store = InMemoryStore::default();
    let _spec = workflow(
        "conditions_from = { kernel = [\"uname\", \"-r\"] }\ndigests = { runner = \"runner.bin\" }",
    );
    let mut runner = runner(&program);
    runner.spec_dir = None;
    let cwd_file = dir.path().join("runner.bin");
    let spec_text = format!(
        "spec = 1\nmeasurement = \"build\"\ncommand = [\"bench\", \"{{model}}\"]\ntimeout = \"10m\"\nrepeat = 2\nconditions_from = {{ kernel = [\"uname\", \"-r\"] }}\ndigests = {{ runner = '{}' }}\n[grid]\nmodel = [\"a\", \"b\"]\n",
        cwd_file.display()
    );
    let spec = Spec::parse(&spec_text).unwrap();
    runner.run(&spec, &mut store, &mut |_| {}).unwrap();
    let run = store.get(RunId(1)).unwrap();
    assert_eq!(
        run.data.conditions.get("kernel").map(String::as_str),
        Some("6.12")
    );
    assert_eq!(
        run.data.conditions.get("runner_sha256").map(String::as_str),
        Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );

    let missing = Spec::parse(&spec_text.replace("runner.bin", "not-there.bin")).unwrap();
    let none = Scripted::with(vec![ok("6.12\n")]);
    let error = runner_with(&none, &NoHttp)
        .run(&missing, &mut InMemoryStore::default(), &mut |_| {})
        .unwrap_err();
    assert!(matches!(error, RunnerError::SetupFailed(_)), "{error}");
}

#[test]
fn setup_receives_only_fixed_env_when_other_env_entries_are_parameterized() {
    let parsed = Spec::parse(
        r#"
        spec = 1
        measurement = "m"
        command = ["bench", "{model}"]
        setup = ["init"]
        timeout = "5s"
        repeat = 1
        [env]
        FIXED = "global"
        MODEL = "{model}"
        [grid]
        model = ["a"]
        "#,
    )
    .unwrap();
    let program = Scripted::with(vec![ok(""), ok(OUTPUT)]);
    let mut store = InMemoryStore::default();
    let recorded = run_all(&parsed, &program, &mut store).unwrap();
    assert_eq!(recorded.len(), 1);
    let envs = program.envs.lock().unwrap();
    assert_eq!(envs[0], vec![("FIXED".to_string(), "global".to_string())]);
    assert_eq!(
        envs[1],
        vec![
            ("FIXED".to_string(), "global".to_string()),
            ("MODEL".to_string(), "a".to_string()),
        ]
    );
}

#[test]
fn streaming_digests_hash_multi_chunk_file_into_conditions() {
    let dir = tempfile::tempdir().unwrap();
    let payload: Vec<u8> = (0..(140 * 1024)).map(|i| (i % 241) as u8).collect();
    std::fs::write(dir.path().join("blob.bin"), &payload).unwrap();
    let parsed = Spec::parse(
        r#"
        spec = 1
        measurement = "m"
        command = ["bench"]
        timeout = "5s"
        repeat = 1
        [digests]
        blob = "blob.bin"
        "#,
    )
    .unwrap();
    let program = Scripted::with(vec![
        Reply::Finished {
            stdout: "",
            code: Some(128),
            timed_out: false,
        },
        ok(OUTPUT),
    ]);
    let mut r = runner(&program);
    r.spec_dir = Some(dir.path().to_path_buf());
    let mut store = InMemoryStore::default();
    let recorded = r.run(&parsed, &mut store, &mut |_| {}).unwrap();
    let run = store.get(recorded[0].id).unwrap();
    assert_eq!(
        run.data.conditions.get("blob_sha256").map(String::as_str),
        Some(ledgerbook_spec::sha256_hex(&payload).as_str())
    );
}

#[test]
fn interrupted_stops_runner_start_and_git_discovery() {
    let dir = tempfile::tempdir().unwrap();
    let parsed = Spec::parse(
        r#"
        spec = 1
        measurement = "m"
        command = ["bench"]
        timeout = "5s"
        repeat = 1
        "#,
    )
    .unwrap();
    let program = Scripted::with(vec![Reply::Interrupted]);
    let mut r = runner(&program);
    r.spec_dir = Some(dir.path().to_path_buf());
    let mut store = InMemoryStore::default();
    let err = r.run(&parsed, &mut store, &mut |_| {}).unwrap_err();
    assert!(matches!(err, RunnerError::Interrupted));
    assert_eq!(program.calls.lock().unwrap().len(), 1);
}

// ---- many runs from one command (ADR dz8c) ----

#[derive(Clone, Copy)]
enum End {
    Exit(i32),
    TimedOut,
    Interrupted,
}

#[derive(Default)]
struct Printer {
    scripts: Mutex<VecDeque<(Vec<Vec<u8>>, End)>>,
    events: Arc<Mutex<Vec<String>>>,
}

impl Printer {
    fn with(scripts: Vec<(Vec<&str>, End)>) -> Printer {
        Printer {
            scripts: Mutex::new(
                scripts
                    .into_iter()
                    .map(|(pieces, end)| {
                        (
                            pieces.into_iter().map(|p| p.as_bytes().to_vec()).collect(),
                            end,
                        )
                    })
                    .collect(),
            ),
            ..Printer::default()
        }
    }

    fn log(&self, event: String) {
        self.events.lock().unwrap().push(event);
    }

    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }
}

fn ended(code: Option<i32>, timed_out: bool) -> Execution {
    Execution {
        stdout: Vec::new(),
        stderr_tail: Vec::new(),
        code,
        elapsed: Duration::from_millis(250),
        peak_memory: Some(2 * 1_048_576),
        tree_peak_footprint: None,
        timed_out,
    }
}

impl Program for Printer {
    fn execute(&self, start: &Start, _: Option<Duration>) -> Result<Execution, sequester::Error> {
        let program = start.program().to_string_lossy().into_owned();
        self.log(format!("step {program}"));
        Ok(ended(Some(if program == "fail" { 1 } else { 0 }), false))
    }

    fn execute_streaming(
        &self,
        _: &Start,
        _: Option<Duration>,
        stdout: &mut dyn FnMut(&[u8]),
    ) -> Result<Execution, sequester::Error> {
        self.log("command".to_string());
        let (pieces, end) = self
            .scripts
            .lock()
            .unwrap()
            .pop_front()
            .expect("the command was started more often than scripted");
        for piece in pieces {
            self.log("piece".to_string());
            stdout(&piece);
        }
        match end {
            End::Exit(code) => Ok(ended(Some(code), false)),
            End::TimedOut => Ok(ended(None, true)),
            End::Interrupted => Err(sequester::Error::Interrupted),
        }
    }

    fn start(&self, _: &Start) -> Result<Box<dyn Service>, sequester::Error> {
        panic!("a spec with lines starts no service")
    }
}

fn lines_spec(extra: &str) -> Spec {
    let repeat = if extra.contains("repeat =") {
        ""
    } else {
        "repeat = 1\n"
    };
    Spec::parse(&format!(
        "spec = 1\nmeasurement = \"cases\"\ncommand = [\"run-cases\"]\ntimeout = \"10m\"\n{repeat}output = \"lines\"\ngroup = \"g\"\n{extra}\n"
    ))
    .expect("a valid spec")
}

fn case(ok: bool) -> String {
    format!(
        "{{\"measurement\":\"x\",\"conditions\":{{\"case\":\"c\"}},\"observations\":[{{\"name\":\"ok\",\"kind\":\"flag\",\"value\":{ok}}}]}}\n"
    )
}

fn run_printing(
    spec: &Spec,
    printer: &Printer,
    store: &mut InMemoryStore,
) -> Result<Vec<RecordedRun>, RunnerError> {
    let events = printer.events.clone();
    runner(printer).run(spec, store, &mut |line| {
        if line.contains("recorded as") {
            events.lock().unwrap().push(format!("recorded: {line}"));
        }
    })
}

fn names_of(store: &InMemoryStore, id: RunId) -> Vec<String> {
    names(store, id)
}

#[test]
fn each_line_is_recorded_as_a_run_as_soon_as_it_is_read() {
    let (one, two) = (case(true), case(false));
    let whole = format!("{one}{two}");
    let (first, rest) = whole.split_at(one.len() + 10);
    let printer = Printer::with(vec![(vec![first, rest], End::Exit(0))]);
    let mut store = InMemoryStore::default();
    let recorded = run_printing(&lines_spec(""), &printer, &mut store).unwrap();
    assert_eq!(recorded.len(), 2);
    assert!(recorded.iter().all(|run| run.completed && run.cell == 1));
    let events = printer.events();
    assert_eq!(events[0], "command");
    assert_eq!(events[1], "piece");
    assert!(
        events[2].starts_with("recorded: ") && events[2].contains("line 1: completed"),
        "{events:?}"
    );
    assert_eq!(
        events[3], "piece",
        "the first line is recorded before the next piece comes"
    );
    assert!(events[4].contains("line 2: completed"), "{events:?}");
    let run = store.get(recorded[0].id).unwrap();
    assert_eq!(names_of(&store, recorded[0].id), ["ok", "completed"]);
    assert_eq!(run.data.group.as_deref(), Some("g"));
    assert_eq!(run.data.measurement, "cases");
    for key in ["case", "batch", "command", "spec_sha256", "os"] {
        assert!(run.data.conditions.contains_key(key), "{key}");
    }
    assert_eq!(
        store.get(recorded[1].id).unwrap().data.observations[0].value,
        Value::Flag(false),
        "a flag the line prints is its own; the line still passed"
    );
}

#[test]
fn a_line_that_is_not_a_run_does_not_pass_and_names_its_number_and_the_next_are_read() {
    let output = format!("{}\nnot json\n{}", case(true), case(true));
    let printer = Printer::with(vec![(vec![&output], End::Exit(0))]);
    let mut store = InMemoryStore::default();
    let recorded = run_printing(&lines_spec(""), &printer, &mut store).unwrap();
    let passed: Vec<bool> = recorded.iter().map(|run| run.completed).collect();
    assert_eq!(passed, [true, false, true]);
    assert_eq!(names_of(&store, recorded[1].id), ["completed"]);
    let events = printer.events();
    assert!(
        events
            .iter()
            .any(|e| e.contains("line 3: not completed (line 3: its output is not a run")),
        "{events:?}"
    );
    assert!(
        events.iter().any(|e| e.contains("line 4: completed")),
        "{events:?}"
    );
}

#[test]
fn a_failed_execution_keeps_its_runs_and_adds_one_that_did_not_pass() {
    let one = case(true);
    let cut = &one[..20];
    let printer = Printer::with(vec![
        (vec![&one, &one], End::Exit(3)),
        (vec![&one, cut], End::TimedOut),
    ]);
    let mut store = InMemoryStore::default();
    let recorded = run_printing(&lines_spec("repeat = 2\n"), &printer, &mut store).unwrap();
    let passed: Vec<bool> = recorded.iter().map(|run| run.completed).collect();
    assert_eq!(
        passed,
        [true, true, false, true, false],
        "a line cut by the limit is not read"
    );
    assert_eq!(names_of(&store, recorded[2].id), ["completed"]);
    let events = printer.events();
    assert!(
        events
            .iter()
            .any(|e| e.contains("not completed (the command exited with code 3)")),
        "{events:?}"
    );
    assert!(
        events.iter().any(|e| e
            .contains("not completed (the command was stopped after its time limit of 10 min)")),
        "{events:?}"
    );
}

#[test]
fn an_interruption_keeps_the_runs_already_recorded() {
    let one = case(true);
    let printer = Printer::with(vec![(vec![&one, &one], End::Interrupted)]);
    let mut store = InMemoryStore::default();
    let error = run_printing(&lines_spec(""), &printer, &mut store).unwrap_err();
    assert!(matches!(error, RunnerError::Interrupted), "{error:?}");
    assert_eq!(store.list(&Filter::default()).unwrap().len(), 2);
}

#[test]
fn warm_up_lines_are_not_recorded_and_the_steps_run_once_per_execution() {
    let one = case(true);
    let printer = Printer::with(vec![
        (vec![&one, &one], End::Exit(0)),
        (vec![&one, &one, &one], End::Exit(0)),
    ]);
    let mut store = InMemoryStore::default();
    let spec = lines_spec("warmup = 1\nprepare = [\"prep\"]\ncleanup = [\"clean\"]\n");
    let recorded = run_printing(&spec, &printer, &mut store).unwrap();
    assert_eq!(recorded.len(), 3);
    let steps: Vec<String> = printer
        .events()
        .into_iter()
        .filter(|e| e.starts_with("step") || e == "command")
        .collect();
    assert_eq!(
        steps,
        [
            "step prep",
            "command",
            "step clean",
            "step prep",
            "command",
            "step clean"
        ]
    );
}

#[test]
fn a_failed_step_or_an_output_with_no_line_is_one_run_that_did_not_pass() {
    let printer = Printer::with(vec![(vec!["\n  \n"], End::Exit(0))]);
    let mut store = InMemoryStore::default();
    let recorded = run_printing(&lines_spec(""), &printer, &mut store).unwrap();
    assert_eq!(recorded.len(), 1);
    assert!(!recorded[0].completed);
    assert!(printer
        .events()
        .iter()
        .any(|e| e.contains("printed no line")));

    let printer = Printer::with(vec![]);
    let mut store = InMemoryStore::default();
    let recorded =
        run_printing(&lines_spec("prepare = [\"fail\"]\n"), &printer, &mut store).unwrap();
    assert_eq!(recorded.len(), 1, "the command did not run");
    assert!(!recorded[0].completed);

    let one = case(true);
    let printer = Printer::with(vec![(vec![&one], End::Exit(0))]);
    let mut store = InMemoryStore::default();
    let recorded =
        run_printing(&lines_spec("cleanup = [\"fail\"]\n"), &printer, &mut store).unwrap();
    let passed: Vec<bool> = recorded.iter().map(|run| run.completed).collect();
    assert_eq!(passed, [true, false]);
}

#[test]
fn a_line_is_stamped_when_it_is_read_unless_it_gives_its_own_time() {
    let own = r#"{"measurement":"x","recorded_at_ms":42,"observations":[{"name":"ok","kind":"flag","value":true}]}"#;
    let output = format!("{own}\n{}", case(true));
    let printer = Printer::with(vec![(vec![&output], End::Exit(0))]);
    let mut store = InMemoryStore::default();
    let recorded = run_printing(&lines_spec(""), &printer, &mut store).unwrap();
    assert_eq!(store.get(recorded[0].id).unwrap().data.recorded_at_ms, 42);
    assert_eq!(
        store.get(recorded[1].id).unwrap().data.recorded_at_ms,
        1_000
    );
}

#[test]
fn observe_entries_read_each_line() {
    let output = "{\"ok\": true}\n{\"ok\": 3}\n";
    let printer = Printer::with(vec![(vec![output], End::Exit(0))]);
    let mut store = InMemoryStore::default();
    let spec = lines_spec("[[observe]]\nname = \"ok\"\npointer = \"/ok\"\nkind = \"flag\"\n");
    let recorded = run_printing(&spec, &printer, &mut store).unwrap();
    let passed: Vec<bool> = recorded.iter().map(|run| run.completed).collect();
    assert_eq!(
        passed,
        [true, false],
        "a pointer that finds no flag fails its line"
    );
    assert_eq!(names_of(&store, recorded[0].id), ["ok", "completed"]);
}

#[test]
fn past_a_limit_the_output_stops_being_read_and_one_run_names_the_limit() {
    let one = case(true);
    let many = one.repeat(MAX_LINES + 5);
    let printer = Printer::with(vec![(vec![&many], End::Exit(0))]);
    let mut store = InMemoryStore::default();
    let recorded = run_printing(&lines_spec(""), &printer, &mut store).unwrap();
    assert_eq!(recorded.len(), MAX_LINES + 1);
    assert!(!recorded[MAX_LINES].completed);
    assert!(printer
        .events()
        .iter()
        .any(|e| e.contains(&format!("more than {MAX_LINES} lines"))));

    let long = format!("{one}{}\n{one}", "x".repeat(MAX_LINE_BYTES + 1));
    let printer = Printer::with(vec![(vec![&long], End::Exit(0))]);
    let mut store = InMemoryStore::default();
    let recorded = run_printing(&lines_spec(""), &printer, &mut store).unwrap();
    let passed: Vec<bool> = recorded.iter().map(|run| run.completed).collect();
    assert_eq!(
        passed,
        [true, false],
        "the line after the long one is not read"
    );
    assert!(printer
        .events()
        .iter()
        .any(|e| e.contains("line 2 is longer than")));
}

#[test]
fn a_spec_with_lines_records_no_time_or_memory_of_the_process() {
    let lines = lines_spec("");
    let listed: Vec<&str> = RECORDED
        .iter()
        .filter(|r| r.recorded_by(&lines))
        .map(|r| r.name)
        .collect();
    assert_eq!(listed, ["completed"]);
}

#[test]
fn cell_service_failure_and_mid_cell_crash_work_with_output_lines() {
    struct LinesWithService {
        printer: Printer,
        services: Mutex<VecDeque<Svc>>,
        events: Arc<Mutex<Vec<String>>>,
    }

    impl Program for LinesWithService {
        fn execute(
            &self,
            start: &Start,
            limit: Option<Duration>,
        ) -> Result<Execution, sequester::Error> {
            self.printer.execute(start, limit)
        }

        fn execute_streaming(
            &self,
            start: &Start,
            limit: Option<Duration>,
            on_bytes: &mut dyn FnMut(&[u8]),
        ) -> Result<Execution, sequester::Error> {
            self.printer.execute_streaming(start, limit, on_bytes)
        }

        fn start(&self, start: &Start) -> Result<Box<dyn Service>, sequester::Error> {
            let words = words(start);
            let behaviour = self.services.lock().unwrap().pop_front().unwrap_or(Svc::Up);
            self.events
                .lock()
                .unwrap()
                .push(format!("start {}", words.join(" ")));
            Ok(Box::new(FakeService {
                exit: match behaviour {
                    Svc::Exits(code) => Some(code),
                    _ => None,
                },
                exit_after: match behaviour {
                    Svc::ExitsAfter { after, code } => Some((after, code)),
                    _ => None,
                },
                state_checks: 0,
                events: self.events.clone(),
                stopped: false,
                unreadable: false,
                footprint: Some(FOOTPRINT_BYTES),
                peak_memory: Some(SERVICE_BYTES),
                stderr_tail: Vec::new(),
            }))
        }
    }

    let parsed = Spec::parse(
        r#"
        spec = 1
        measurement = "m"
        command = ["emit"]
        output = "lines"
        timeout = "5s"
        repeat = 2
        [service]
        command = ["srv"]
        ready = "http://127.0.0.1/ready"
        ready_timeout = "5s"
        lifetime = "cell"
        "#,
    )
    .unwrap();

    let down = LinesWithService {
        printer: Printer::with(vec![]),
        services: Mutex::new(vec![Svc::Exits(Some(7))].into()),
        events: Arc::new(Mutex::new(Vec::new())),
    };
    let mut store = InMemoryStore::default();
    let recorded = runner_with(&down, &FixedHttp(200))
        .run(&parsed, &mut store, &mut |_| {})
        .unwrap();
    assert_eq!(recorded.len(), 2);
    assert!(recorded.iter().all(|r| !r.completed));

    let one = case(true);
    let crash = LinesWithService {
        printer: Printer::with(vec![(vec![&one], End::Exit(0))]),
        services: Mutex::new(
            vec![Svc::ExitsAfter {
                after: 2,
                code: Some(11),
            }]
            .into(),
        ),
        events: Arc::new(Mutex::new(Vec::new())),
    };
    let mut store = InMemoryStore::default();
    let recorded = runner_with(&crash, &FixedHttp(200))
        .run(&parsed, &mut store, &mut |_| {})
        .unwrap();
    assert_eq!(
        recorded.iter().map(|r| r.completed).collect::<Vec<_>>(),
        [true, false]
    );
}

#[test]
fn cleanup_runs_after_interrupt_in_standard_and_lines_runs() {
    let standard = Spec::parse(
        r#"
        spec = 1
        measurement = "m"
        command = ["bench"]
        prepare = ["prep"]
        cleanup = ["clean"]
        timeout = "5s"
        repeat = 1
        "#,
    )
    .unwrap();
    let program = Scripted::with(vec![ok(""), Reply::Interrupted, ok("")]);
    let mut store = InMemoryStore::default();
    let err = run_all(&standard, &program, &mut store).unwrap_err();
    assert!(matches!(err, RunnerError::Interrupted));
    let called: Vec<String> = program
        .calls
        .lock()
        .unwrap()
        .iter()
        .map(|(w, _)| w[0].clone())
        .collect();
    assert_eq!(called, ["prep", "bench", "clean"]);

    let lines = Spec::parse(
        r#"
        spec = 1
        measurement = "m"
        command = ["emit"]
        output = "lines"
        prepare = ["prep"]
        cleanup = ["clean"]
        timeout = "5s"
        repeat = 1
        "#,
    )
    .unwrap();
    let printer = Printer::with(vec![(vec![], End::Interrupted)]);
    let mut store = InMemoryStore::default();
    let err = run_printing(&lines, &printer, &mut store).unwrap_err();
    assert!(matches!(err, RunnerError::Interrupted));
    assert!(
        printer.events().iter().any(|e| e == "step clean"),
        "cleanup must run after interrupted streaming command: {:?}",
        printer.events()
    );
}
