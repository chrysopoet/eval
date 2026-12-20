//! A product that depends on ledgerbook, as `weighhouse` or any program that adopts it will: it finds the store of
//! its project through workroom, runs a measurement spec, and reads the results back. Every step
//! uses a library crate.
//! The organisation's product principle says a product must be usable "without a shim"; this test is
//! that rule, run.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use ledgerbook::domain::{Observation, RunData, Value};
use ledgerbook::store::{record, Filter, RunStore};
use ledgerbook::summary::{
    check_completed, check_median_at_most, check_one_value, compare_groups, compare_numbers,
    not_worse_within, summarise, Bound, GroupComparison, Runs, Side,
};
use ledgerbook_run::machine_conditions;
use ledgerbook_runner::Runner;
use ledgerbook_spec::{sha256_hex, Spec};
use ledgerbook_sqlite::SqliteStore;
use sequester_process::System;
use workroom_fs::Place;

/// A machine for one test: a home, a project below it, and a command that prints a run.
struct Machine {
    home: PathBuf,
    project: PathBuf,
    script: PathBuf,
}

impl Machine {
    fn new(name: &str) -> Machine {
        let base =
            std::env::temp_dir().join(format!("ledgerbook-consumer-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (home, project) = (base.join("home"), base.join("home/project"));
        fs::create_dir_all(project.join("src")).unwrap();
        let script = project.join("bench.sh");
        fs::write(
            &script,
            "#!/bin/sh\nprintf '%s' '{\"measurement\":\"cold-load\",\"observations\":[{\"name\":\"prompt_ms\",\"kind\":\"number\",\"value\":8944,\"unit\":\"ms\",\"better\":\"lower\"}]}'\n",
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        Machine {
            home: fs::canonicalize(&home).unwrap(),
            project: fs::canonicalize(&project).unwrap(),
            script,
        }
    }
}

impl Machine {
    /// Where the product runs: this machine's home, from the project's directory.
    fn place(&self) -> Place {
        Place {
            home: self.home.clone(),
            real_home: self.home.clone(),
            working_dir: self.project.clone(),
        }
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.home.parent().unwrap());
    }
}

#[test]
fn a_product_finds_the_store_of_its_project_runs_a_spec_and_reads_the_results() {
    let machine = Machine::new("full");

    // The project has a workspace, made once with workroom. Any directory below it finds the store,
    // and the workspace is held while the store is used.
    let room = workroom_fs::workroom(&machine.place());
    room.create("bench", &machine.project, false)
        .expect("create the workspace");
    let found = ledgerbook_sqlite::locate_store(&room, &machine.project.join("src"))
        .expect("find the store");
    let store_file = found.file.clone();
    assert!(
        store_file.starts_with(workroom_fs::data_root(&machine.home)),
        "{store_file:?}"
    );

    // A measurement is a spec. The product composes the runner from the adapters it wants.
    let text = format!(
        "spec = 1\nmeasurement = \"cold-load\"\ncommand = ['sh', '{}', '{{model}}']\ntimeout = \"1m\"\nrepeat = 2\n\n[grid]\nmodel = [\"devstral\", \"qwen\"]\n",
        machine.script.display()
    );
    let spec = Spec::parse(&text).expect("a valid spec");
    let mut store = SqliteStore::open(&store_file).expect("open the store");
    let program = System::default();
    let http = ledgerbook_http::System;
    let clock = || 1_700_000_000_000;
    let never = || false;
    let runner = Runner {
        program: &program,
        clock: &clock,
        machine: machine_conditions(),
        spec_sha256: sha256_hex(text.as_bytes()),
        http: &http,
        poll: Duration::from_millis(50),
        interrupted: &never,
        batch: "b1".to_string(),
        seed: 1,
        spec_dir: None,
    };
    let recorded = runner
        .run(&spec, &mut store, &mut |_| {})
        .expect("run the spec");
    assert_eq!(recorded.len(), 4);
    assert!(recorded.iter().all(|run| run.completed));

    // The results are read back through the core, from the same store.
    let filter = Filter {
        measurement: Some("cold-load".into()),
        ..Filter::default()
    };
    let runs = store.list(&filter).expect("list the runs");
    assert_eq!(runs.len(), 4);
    assert!(
        runs.iter()
            .all(|run| run.data.conditions.get("os").map(String::as_str)
                == Some(std::env::consts::OS)),
        "every run says which machine it ran on"
    );
    let groups = summarise(&runs, "wall_time", Runs::Completed).expect("summarise");
    let keys: Vec<&str> = groups.iter().map(|g| g.key.as_str()).collect();
    assert_eq!(keys, ["devstral", "qwen"]);
    let (a, b) = (
        groups[0].number.as_ref().unwrap(),
        groups[1].number.as_ref().unwrap(),
    );
    compare_numbers("wall_time", a, b).expect("the two groups compare");
}

/// A product that predicts a value and measures it records both, and reads back how far its
/// predictions are from what was measured, and which of two predictors is closer.
#[test]
fn predictions_are_summarised_and_compared_through_the_library() {
    let machine = Machine::new("predictions");
    let mut store = SqliteStore::open(&machine.project.join("fit.db")).expect("open the store");
    for (group, measured) in [("old", [80.0, 82.0]), ("new", [101.0, 102.0])] {
        for measured in measured {
            let run = RunData {
                measurement: "fit".into(),
                group: Some(group.into()),
                recorded_at_ms: 1_700_000_000_000,
                conditions: Default::default(),
                observations: vec![Observation {
                    name: "memory".into(),
                    value: Value::Predicted {
                        predicted: 100.0,
                        measured,
                        unit: "GB".into(),
                    },
                }],
                raw: None,
            };
            record(&mut store, run).expect("record the run");
        }
    }
    let runs = store.list(&Filter::default()).expect("list the runs");
    let groups = summarise(&runs, "memory", Runs::Completed).expect("summarise");
    let keys: Vec<&str> = groups.iter().map(|g| g.key.as_str()).collect();
    assert_eq!(keys, ["new", "old"]);
    let new = groups[0].predicted.as_ref().expect("predictions");
    assert_eq!(new.error.max, 2.0, "the largest error is 2%");
    assert!(new.signed_error.min > 0.0, "the predictions ran low");
    let compared = compare_groups("memory", &groups[1], &groups[0]).expect("the groups compare");
    assert_eq!(
        compared.favoured(),
        Some(Side::B),
        "a program asks which side the verdict names, whatever the kind of the groups"
    );
    let GroupComparison::Spread(compared) = compared else {
        panic!("predictions compare by their spreads");
    };
    assert_eq!(compared.better, Some(Side::B), "new is closer");
}

#[test]
fn a_program_checks_through_the_library_that_every_run_completed_and_gave_one_digest() {
    let machine = Machine::new("required");
    let mut store = SqliteStore::open(&machine.project.join("install.db")).expect("open the store");
    for (passed, digest) in [(true, "f078"), (true, "f078"), (false, "dead")] {
        let run = RunData {
            measurement: "install".into(),
            group: Some("x86_64".into()),
            recorded_at_ms: 1_700_000_000_000,
            conditions: Default::default(),
            observations: vec![
                Observation {
                    name: "completed".into(),
                    value: Value::Flag(passed),
                },
                Observation {
                    name: "digest".into(),
                    value: Value::Text(digest.into()),
                },
            ],
            raw: None,
        };
        record(&mut store, run).expect("record the run");
    }
    let runs = store.list(&Filter::default()).expect("list the runs");
    let passed = check_completed(&runs);
    assert_eq!((passed.runs, passed.failed, passed.met), (3, 1, false));
    assert!(
        check_one_value(&runs, "digest", Runs::Completed).met,
        "the runs that passed gave one digest; the failed one is left out"
    );
    assert!(!check_one_value(&runs, "digest", Runs::All).met);
}

#[test]
fn a_program_checks_through_the_library_a_bound_on_a_median_and_a_tolerance() {
    let machine = Machine::new("bounded");
    let mut store = SqliteStore::open(&machine.project.join("read.db")).expect("open the store");
    for (group, value) in [("host", 100.0), ("host", 101.0), ("host", 102.0)]
        .into_iter()
        .chain([("image", 120.0), ("image", 121.0), ("image", 122.0)])
    {
        let run = RunData {
            measurement: "read".into(),
            group: Some(group.into()),
            recorded_at_ms: 1_700_000_000_000,
            conditions: Default::default(),
            observations: vec![Observation {
                name: "read_ms".into(),
                value: Value::Number {
                    value,
                    unit: "ms".into(),
                    better: ledgerbook::domain::Direction::LowerIsBetter,
                },
            }],
            raw: None,
        };
        record(&mut store, run).expect("record the run");
    }
    let runs = store.list(&Filter::default()).expect("list the runs");
    let groups = summarise(&runs, "read_ms", Runs::Completed).expect("summarise");
    assert!(
        check_median_at_most(&groups, "read_ms", &Bound::number(121.0))
            .unwrap()
            .met
    );
    assert_eq!(
        check_median_at_most(&groups, "read_ms", &Bound::number(110.0))
            .unwrap()
            .over,
        ["image"]
    );
    let (host, image) = (&groups[0], &groups[1]);
    let compared = compare_groups("read_ms", host, image).expect("compare");
    // image is worse than host by 20 of host's median of 101, about 19.8 %.
    assert!(not_worse_within("read_ms", host, image, &compared, Side::B, 25.0).unwrap());
    assert!(!not_worse_within("read_ms", host, image, &compared, Side::B, 15.0).unwrap());
}

/// Answers 200 to every request on a local port, for a service's ready URL and a request to it.
fn serve_ok() -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a local port");
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        }
    });
    base
}

/// A product that predicts the memory of a server checks its predictor with one spec: the server is
/// the spec's service, there is no command, and the predictor's number is recorded against the
/// memory the service used, which `summarise` reads back as the error of the predictions.
#[test]
fn a_predictor_of_the_memory_of_a_service_is_checked_with_a_spec_without_a_command() {
    let machine = Machine::new("predicted-service");
    let base = serve_ok();
    let service = machine.project.join("server.sh");
    fs::write(&service, "#!/bin/sh\nexec sleep 60\n").unwrap();
    let predictor = machine.project.join("predict.sh");
    fs::write(
        &predictor,
        "#!/bin/sh\nprintf '%s' '{\"bytes\": 2097152}'\n",
    )
    .unwrap();
    let text = format!(
        "spec = 1\nmeasurement = \"server\"\ngroup = \"server\"\ntimeout = \"1m\"\nrepeat = 2\n\n[service]\ncommand = ['sh', '{}']\nready = \"{base}/health\"\nready_timeout = \"1m\"\nlifetime = \"run\"\n\n[[prediction]]\nname = \"memory_estimate\"\nof = \"service_peak_memory\"\ncommand = ['sh', '{}']\nvalue = \"/bytes\"\nunit = \"bytes\"\n",
        service.display(),
        predictor.display()
    );
    let spec = Spec::parse(&text).expect("a valid spec");
    ledgerbook_runner::check(&spec).expect("the runner can pair the prediction");
    let mut store = SqliteStore::open(&machine.project.join("server.db")).expect("open the store");
    let program = System::default();
    let http = ledgerbook_http::System;
    let clock = || 1_700_000_000_000;
    let never = || false;
    let runner = Runner {
        program: &program,
        clock: &clock,
        machine: machine_conditions(),
        spec_sha256: sha256_hex(text.as_bytes()),
        http: &http,
        poll: Duration::from_millis(20),
        interrupted: &never,
        batch: "b1".to_string(),
        seed: 1,
        spec_dir: None,
    };
    let recorded = runner
        .run(&spec, &mut store, &mut |_| {})
        .expect("run the spec");
    assert_eq!(recorded.len(), 2);
    assert!(recorded.iter().all(|run| run.completed));

    let runs = store.list(&Filter::default()).expect("list the runs");
    let groups = summarise(&runs, "memory_estimate", Runs::Completed).expect("summarise");
    let predicted = groups[0].predicted.as_ref().expect("predictions");
    assert_eq!(
        predicted.unit, "MiB",
        "the prediction is in the unit of what it predicts"
    );
    assert_eq!(predicted.error.count, 2);
}

#[test]
fn a_directory_without_a_workspace_has_no_store_and_says_so_without_naming_a_command() {
    let machine = Machine::new("none");
    let room = workroom_fs::workroom(&machine.place());
    let error = ledgerbook_sqlite::locate_store(&room, &machine.project).unwrap_err();
    assert_eq!(error, workroom::Error::NoWorkspace);
    // The library's words are its own: they do not tell a caller to run a command it may not have.
    let text = error.to_string();
    assert!(!text.contains("init") && !text.contains("--db"), "{text}");
}

/// A run that failed keeps what it measured. Another product reads its group without it, and sees
/// how many runs were left out.
#[test]
fn a_failed_run_is_left_out_of_a_summary_and_counted() {
    let machine = Machine::new("failed-runs");
    let mut store = SqliteStore::open(&machine.project.join("fit.db")).expect("open the store");
    for (measured, passed) in [(110.0, true), (112.0, true), (300.0, false)] {
        let run = RunData {
            measurement: "fit".into(),
            group: Some("formula".into()),
            recorded_at_ms: 1_700_000_000_000,
            conditions: Default::default(),
            observations: vec![
                Observation {
                    name: "memory".into(),
                    value: Value::Predicted {
                        predicted: 100.0,
                        measured,
                        unit: "GB".into(),
                    },
                },
                Observation {
                    name: "completed".into(),
                    value: Value::Flag(passed),
                },
            ],
            raw: None,
        };
        record(&mut store, run).expect("record the run");
    }
    let runs = store.list(&Filter::default()).expect("list the runs");

    let read = summarise(&runs, "memory", Runs::Completed).expect("summarise");
    assert_eq!((read[0].runs, read[0].not_completed), (3, 1));
    assert_eq!(
        read[0].predicted.as_ref().expect("predictions").error.max,
        12.0
    );

    let every = summarise(&runs, "memory", Runs::All).expect("summarise");
    assert_eq!(every[0].not_completed, 0);
    assert_eq!(
        every[0].predicted.as_ref().expect("predictions").error.max,
        200.0
    );
}

/// A product that measures several workloads at once runs a tool that prints JSON of its own, as N
/// copies released together, with no wrapper: the spec's `copies` grid and its `[[observe]]` entries
/// are read by the libraries, and the copies' numbers come back combined, one group per N.
#[test]
fn copies_of_a_tool_that_prints_its_own_json_are_run_together_and_read_back_by_group() {
    let machine = Machine::new("copies");
    let tool = machine.project.join("tool.sh");
    fs::write(
        &tool,
        "#!/bin/sh\nprintf '%s' '{\"result\": {\"memory_mib\": 64, \"ok\": true}, \"version\": \"1.0\"}'\n",
    )
    .unwrap();
    let text = format!(
        "spec = 1\nmeasurement = \"together\"\ngroup = \"n{{copies}}\"\ncommand = ['sh', '{}']\ntimeout = \"1m\"\nrepeat = 2\n\n[[observe]]\nname = \"memory\"\npointer = \"/result/memory_mib\"\nunit = \"MiB\"\nbetter = \"lower\"\n\n[[observe]]\nname = \"ok\"\npointer = \"/result/ok\"\nkind = \"flag\"\n\n[grid]\ncopies = [1, 3]\n",
        tool.display()
    );
    let spec = Spec::parse(&text).expect("a valid spec");
    ledgerbook_runner::check(&spec).expect("the runner accepts the spec");
    let mut store = SqliteStore::open(&machine.project.join("copies.db")).expect("open the store");
    let program = System::default();
    let http = ledgerbook_http::System;
    let clock = || 1_700_000_000_000;
    let never = || false;
    let runner = Runner {
        program: &program,
        clock: &clock,
        machine: machine_conditions(),
        spec_sha256: sha256_hex(text.as_bytes()),
        http: &http,
        poll: Duration::from_millis(20),
        interrupted: &never,
        batch: "b1".to_string(),
        seed: 1,
        spec_dir: None,
    };
    let recorded = runner
        .run(&spec, &mut store, &mut |_| {})
        .expect("run the spec");
    assert_eq!(recorded.len(), 4, "one run per repetition, not per copy");
    assert!(recorded.iter().all(|run| run.completed));

    let runs = store.list(&Filter::default()).expect("list the runs");
    let copies: Vec<&str> = runs
        .iter()
        .map(|run| run.data.conditions["copies"].as_str())
        .collect();
    assert_eq!(copies, ["1", "1", "3", "3"], "copies is a condition");
    let groups = summarise(&runs, "memory_sum", Runs::Completed).expect("summarise");
    let sums: Vec<(&str, f64)> = groups
        .iter()
        .map(|g| (g.key.as_str(), g.number.as_ref().unwrap().spread.median))
        .collect();
    assert_eq!(sums, [("n1", 64.0), ("n3", 192.0)]);
    let passed = summarise(&runs, "copies_passed", Runs::Completed).expect("summarise");
    assert_eq!(passed[1].number.as_ref().unwrap().spread.max, 3.0);
    let wall = summarise(&runs, "wall_time", Runs::Completed).expect("summarise");
    compare_numbers(
        "wall_time",
        wall[0].number.as_ref().unwrap(),
        wall[1].number.as_ref().unwrap(),
    )
    .expect("one copy and three copies compare");
}

/// A product that times a command whose output is not a run (ADR dz8c): with `output = "none"`
/// the libraries discard what it prints and keep what the runner measures, and the run passes.
#[test]
fn a_command_whose_output_is_not_read_is_timed_and_passes() {
    let machine = Machine::new("output-none");
    let text = "spec = 1\nmeasurement = \"start\"\ngroup = \"start\"\ncommand = ['sh', '-c', 'echo starting; echo not json']\ntimeout = \"1m\"\nrepeat = 2\noutput = \"none\"\n";
    let spec = Spec::parse(text).expect("a valid spec");
    ledgerbook_runner::check(&spec).expect("the runner accepts the spec");
    let mut store = SqliteStore::open(&machine.project.join("none.db")).expect("open the store");
    let program = System::default();
    let http = ledgerbook_http::System;
    let clock = || 1_700_000_000_000;
    let never = || false;
    let runner = Runner {
        program: &program,
        clock: &clock,
        machine: machine_conditions(),
        spec_sha256: sha256_hex(text.as_bytes()),
        http: &http,
        poll: Duration::from_millis(20),
        interrupted: &never,
        batch: "b1".to_string(),
        seed: 1,
        spec_dir: None,
    };
    let recorded = runner
        .run(&spec, &mut store, &mut |_| {})
        .expect("run the spec");
    assert_eq!(recorded.len(), 2);
    assert!(recorded.iter().all(|run| run.completed));
    let runs = store.list(&Filter::default()).expect("list the runs");
    let names: Vec<&str> = runs[0]
        .data
        .observations
        .iter()
        .map(|o| o.name.as_str())
        .collect();
    // On macOS the real system also gives the command's process-tree footprint (ADR 23x5).
    let expected: &[&str] = if cfg!(target_os = "macos") {
        &[
            "wall_time",
            "completed",
            "peak_memory",
            "tree_peak_footprint",
        ]
    } else {
        &["wall_time", "completed", "peak_memory"]
    };
    assert_eq!(names, expected);
    let wall = summarise(&runs, "wall_time", Runs::Completed).expect("summarise");
    assert_eq!(wall[0].runs, 2);
}

/// A product that runs many cases in one process (ADR dz8c): its tool loads once and prints one
/// result on each line. The spec's `output = "lines"` records each line as a run while the tool
/// runs, keeps the runs of a tool stopped at its limit, adds a run that did not pass for a tool
/// that fails, and the pass rates of two groups are compared by their counts.
#[test]
fn a_tool_that_prints_a_run_on_each_line_is_recorded_one_run_per_line() {
    let machine = Machine::new("lines");
    let case = |ok: bool| format!("{{\"case\": \"c\", \"ok\": {ok}}}");
    let script = |name: &str, body: String| {
        let path = machine.project.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
        path
    };
    let good = script(
        "good.sh",
        format!(
            "echo '{}'\necho '{}'\necho '{}'\n",
            case(true),
            case(true),
            case(true)
        ),
    );
    let bad = script(
        "bad.sh",
        format!("echo '{}'\necho '{}'\nexit 3\n", case(true), case(false)),
    );
    let stuck = script(
        "stuck.sh",
        format!("echo '{}'\necho '{}'\nsleep 30\n", case(true), case(true)),
    );
    let text = format!(
        "spec = 1\nmeasurement = \"cases\"\ngroup = \"{{cell}}\"\ntimeout = \"2s\"\nrepeat = 1\noutput = \"lines\"\n\n[[observe]]\nname = \"ok\"\npointer = \"/ok\"\nkind = \"flag\"\n\n[[cell]]\nname = \"good\"\ncommand = ['sh', '{}']\n\n[[cell]]\nname = \"bad\"\ncommand = ['sh', '{}']\n\n[[cell]]\nname = \"stuck\"\ncommand = ['sh', '{}']\n",
        good.display(),
        bad.display(),
        stuck.display()
    );
    let spec = Spec::parse(&text).expect("a valid spec");
    ledgerbook_runner::check(&spec).expect("the runner accepts the spec");
    let mut store = SqliteStore::open(&machine.project.join("lines.db")).expect("open the store");
    let program = System::default();
    let http = ledgerbook_http::System;
    let clock = || 1_700_000_000_000;
    let never = || false;
    let runner = Runner {
        program: &program,
        clock: &clock,
        machine: machine_conditions(),
        spec_sha256: sha256_hex(text.as_bytes()),
        http: &http,
        poll: Duration::from_millis(20),
        interrupted: &never,
        batch: "b1".to_string(),
        seed: 1,
        spec_dir: None,
    };
    let recorded = runner
        .run(&spec, &mut store, &mut |_| {})
        .expect("run the spec");
    let passed: Vec<(usize, bool)> = recorded
        .iter()
        .map(|run| (run.cell, run.completed))
        .collect();
    assert_eq!(
        passed,
        [
            (1, true),
            (1, true),
            (1, true),
            (2, true),
            (2, true),
            (2, false),
            (3, true),
            (3, true),
            (3, false)
        ],
        "one run per line, and one that did not pass for a bad exit and for the limit"
    );
    let runs = store.list(&Filter::default()).expect("list the runs");
    assert!(
        runs.iter().all(|run| run
            .data
            .observations
            .iter()
            .all(|o| o.name != "wall_time" && o.name != "peak_memory")),
        "the process's time and memory are not a run's"
    );

    let groups = summarise(&runs, "completed", Runs::Completed).expect("summarise");
    let keys: Vec<&str> = groups.iter().map(|g| g.key.as_str()).collect();
    assert_eq!(keys, ["bad", "good", "stuck"]);
    let compared = compare_groups("completed", &groups[1], &groups[0]).expect("flags compare");
    assert_eq!(
        compared.favoured(),
        None,
        "3 of 3 against 2 of 3 is within the noise"
    );
    let GroupComparison::Flags(compared) = compared else {
        panic!("flags compare by their counts");
    };
    assert_eq!((compared.a.completed, compared.a.total), (3, 3));
    assert_eq!((compared.b.completed, compared.b.total), (2, 3));
    assert!(
        (compared.p_value - 1.0).abs() < 1e-9,
        "{}",
        compared.p_value
    );
    assert_eq!(
        compared.larger, None,
        "three runs against three are within the noise"
    );
}

/// A product that measures in sittings (ADR yufv): it runs a spec twice, interleaved, with an untimed
/// step before each run, reads back the last batch only, gets a report against a baseline, tags the
/// runs of a mistaken batch, and removes them, all through the libraries.
#[test]
fn a_product_runs_batches_reports_the_last_and_takes_a_mistake_back() {
    use ledgerbook::workflow::{latest_batch, report, BATCH};
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("bench.sh");
    fs::write(
        &script,
        "#!/bin/sh\nprintf '{\"measurement\":\"x\",\"observations\":[{\"name\":\"ok\",\"kind\":\"flag\",\"value\":true}]}'\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let text = format!(
        "spec = 1\nmeasurement = \"sittings\"\ncommand = [\"{}\"]\ntimeout = \"1m\"\nrepeat = 2\norder = \"interleaved\"\nprepare = [\"true\"]\n[[cell]]\nname = \"a\"\n[[cell]]\nname = \"b\"\n",
        script.display()
    );
    let spec = Spec::parse(&text).unwrap();
    let mut store = SqliteStore::in_memory().unwrap();
    let program = System::default();
    let http = ledgerbook_http::System;
    let never = || false;
    for (batch, at) in [("first", 1_000), ("second", 2_000)] {
        let clock = move || at;
        let runner = Runner {
            program: &program,
            clock: &clock,
            machine: machine_conditions(),
            spec_sha256: sha256_hex(text.as_bytes()),
            http: &http,
            poll: Duration::from_millis(50),
            interrupted: &never,
            batch: batch.to_string(),
            seed: 1,
            spec_dir: None,
        };
        runner.run(&spec, &mut store, &mut |_| {}).unwrap();
    }
    let all = store.list(&Filter::default()).unwrap();
    assert_eq!(all.len(), 8);
    let last = latest_batch(&all).unwrap();
    assert_eq!(last, "second");
    let only_last = Filter {
        conditions: [(BATCH.to_string(), last)].into_iter().collect(),
        ..Filter::default()
    };
    let runs = store.list(&only_last).unwrap();
    assert_eq!(runs.len(), 4);
    let rows = report(&runs, "wall_time", Runs::Completed, Some("a")).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[1].within_spread.is_some(), "b is compared with a");

    // The first batch was a mistake: tagged, left out, then removed.
    let first: Vec<_> = all
        .iter()
        .filter(|run| run.data.conditions.get(BATCH).map(String::as_str) == Some("first"))
        .map(|run| run.id)
        .collect();
    store.tag(&first, "mistake").unwrap();
    let kept = Filter {
        without_tags: vec!["mistake".into()],
        ..Filter::default()
    };
    assert_eq!(store.list(&kept).unwrap().len(), 4);
    assert_eq!(store.delete(&first).unwrap(), 4);
    assert_eq!(store.list(&Filter::default()).unwrap().len(), 4);
}

/// A product that comes to a store it did not fill (ADR yufv): it runs a spec under a batch made by
/// the core's rule, asks what the store holds, finds the names to read back, is told which names are
/// there when it asks for one that is not, and summarises every observation, all through the
/// libraries.
#[test]
fn a_product_learns_what_a_store_holds_and_is_told_the_names_that_exist() {
    use ledgerbook::error::LookupError;
    use ledgerbook::overview::{check_names, describe};
    use ledgerbook::summary::summarise_all;
    use ledgerbook::workflow::new_batch;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("bench.sh");
    fs::write(
        &script,
        "#!/bin/sh\nprintf '{\"measurement\":\"x\",\"observations\":[{\"name\":\"tokens\",\"kind\":\"number\",\"value\":3,\"unit\":\"count\",\"better\":\"higher\"}]}'\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let text = format!(
        "spec = 1\nmeasurement = \"decode\"\ncommand = [\"{}\"]\ntimeout = \"1m\"\nrepeat = 2\n[grid]\nmodel = [\"a\", \"b\"]\n",
        script.display()
    );
    let spec = Spec::parse(&text).unwrap();
    let mut store = SqliteStore::in_memory().unwrap();
    let program = System::default();
    let http = ledgerbook_http::System;
    let never = || false;
    let clock = || 1_796_570_376_310;
    let batch = new_batch(clock(), 42);
    let runner = Runner {
        program: &program,
        clock: &clock,
        machine: machine_conditions(),
        spec_sha256: sha256_hex(text.as_bytes()),
        http: &http,
        poll: Duration::from_millis(50),
        interrupted: &never,
        batch: batch.id.clone(),
        seed: batch.seed,
        spec_dir: None,
    };
    runner.run(&spec, &mut store, &mut |_| {}).unwrap();

    let all = describe(&store, &Filter::default()).unwrap();
    assert_eq!(all.len(), 1);
    let decode = &all[0];
    assert_eq!(decode.measurement, "decode");
    assert_eq!(decode.runs, 4);
    assert_eq!(decode.groups, ["a", "b"]);
    assert_eq!(decode.last_batch.as_deref(), Some(batch.id.as_str()));
    assert!(batch.id.starts_with("20261206T151936-"), "{}", batch.id);
    let names: Vec<&str> = decode
        .observations
        .iter()
        .map(|o| o.name.as_str())
        .collect();
    assert!(
        names.contains(&"tokens") && names.contains(&"wall_time"),
        "{names:?}"
    );

    assert_eq!(check_names(&store, "decode", Some("tokens")), Ok(()));
    let wrong = check_names(&store, "decode", Some("token")).unwrap_err();
    assert!(matches!(wrong, LookupError::UnknownObservation { .. }));
    assert!(wrong.known().unwrap().contains(&"tokens".to_string()));

    let runs = store.list(&Filter::default()).unwrap();
    let summaries = summarise_all(&runs, Runs::Completed).unwrap();
    assert_eq!(
        summaries[0].0, "tokens",
        "the command's own observation comes first"
    );
    assert!(summaries.iter().all(|(_, groups)| groups.len() == 2));
}

/// A product that records how each run ended, as text, reads back how many runs of each group
/// ended each way (ADR j3at).
#[test]
fn texts_are_counted_per_group_through_the_library() {
    let machine = Machine::new("texts");
    let mut store = SqliteStore::open(&machine.project.join("probe.db")).expect("open the store");
    for (group, outcome) in [
        ("on", "exited"),
        ("on", "exited"),
        ("off", "fault"),
        ("off", "exited"),
        ("off", "fault"),
    ] {
        let run = RunData {
            measurement: "probe".into(),
            group: Some(group.into()),
            recorded_at_ms: 1_700_000_000_000,
            conditions: Default::default(),
            observations: vec![Observation {
                name: "outcome".into(),
                value: Value::Text(outcome.into()),
            }],
            raw: None,
        };
        record(&mut store, run).expect("record the run");
    }
    let runs = store.list(&Filter::default()).expect("list the runs");
    let groups = summarise(&runs, "outcome", Runs::Completed).expect("summarise");
    let counted: Vec<(&str, Vec<(&str, usize)>)> = groups
        .iter()
        .map(|g| {
            let texts = g.texts.as_ref().expect("texts");
            (
                g.key.as_str(),
                texts
                    .values
                    .iter()
                    .map(|v| (v.value.as_str(), v.count))
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        counted,
        [
            ("off", vec![("fault", 2), ("exited", 1)]),
            ("on", vec![("exited", 2)])
        ]
    );
}
