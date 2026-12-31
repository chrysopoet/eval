//! End-to-end tests for `spec check`, `spec run`, services, observers, copies, and batches.

mod common;

use std::process::Stdio;

use common::*;

/// A command holds its workspace while it uses the store, so poet-workspace does not rename or delete it
/// under the command.
#[cfg(unix)]
#[test]
fn a_running_spec_holds_its_workspace() {
    let machine = Machine::new("held");
    let folder = machine.folder("projects/anvil");
    machine.init(&folder, "anvil");
    let (started, go) = (machine.root.join("started"), machine.root.join("go"));
    let script = folder.join("wait.sh");
    std::fs::write(
        &script,
        format!(
            "touch '{}'\nwhile [ ! -f '{}' ]; do sleep 0.01; done\nprintf '%s' '{FLAG_RUN}'\n",
            started.display(),
            go.display()
        ),
    )
    .unwrap();
    let spec = write_spec(&folder, "held", &script, "");
    let child = machine
        .command(&folder, &["spec", "run", spec.to_str().unwrap()])
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let waited = std::time::Instant::now();
    while !started.exists() {
        assert!(
            waited.elapsed() < std::time::Duration::from_secs(30),
            "the spec never started its command"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let refused = machine.room().delete("anvil");
    std::fs::write(&go, "").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(
        refused.map(|_| ()),
        Err(poet_workspace::Error::InUse {
            workspace: poet_workspace::Name::parse("anvil").unwrap(),
            product: "poet-eval".into()
        })
    );
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    assert!(
        machine.room().delete("anvil").is_ok(),
        "the hold ends with the command"
    );
}

#[test]
fn selected_preview_counts_executions_without_revealing_arguments_or_environment() {
    let dir = spec_dir("preview");
    let store = Store::new("preview");
    let file = dir.join("preview.toml");
    std::fs::write(
        &file,
        r#"spec=1
measurement="m"
command=["echo","private-value"]
output="lines"
group="same"
repeat=2
warmup=1
order="interleaved"
timeout="3s"
env={PRIVATE="private-value"}
[grid]
size=[1,2]
"#,
    )
    .unwrap();
    let result = store.run(
        &[
            "--json",
            "spec",
            "check",
            file.to_str().unwrap(),
            "--cell",
            "same",
        ],
        "",
    );
    assert_eq!(code(&result), Some(0), "{}", stderr(&result));
    assert!(!stdout(&result).contains("private-value"));
    assert_matches(&schema_document(), "spec_check", &stdout(&result));
    let doc = json_of(&stdout(&result));
    assert_eq!(doc["execution"]["recorded_executions"], 4);
    assert_eq!(doc["execution"]["group_matches"]["same"], 2);
    assert_eq!(doc["execution"]["timeout_ms"], 3000);
    assert!(doc["recorded_runs"].is_null());
}

#[test]
fn spec_check_lists_the_cells_and_runs_nothing() {
    let dir = spec_dir("check");
    let store = Store::new("spec-check");
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    let spec = write_spec(&dir, "check", &script, "");
    let document = schema_document();
    let output = store.run(&["--json", "spec", "check", spec.to_str().unwrap()], "");
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    assert_matches(&document, "spec_check", &stdout(&output));
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(value["cells"].as_array().map(Vec::len), Some(2));
    assert_eq!(value["recorded_runs"], serde_json::json!(4));
    assert_eq!(listed_runs(&store), 0);
}

#[test]
fn spec_run_records_every_recorded_run_and_no_warm_up_run() {
    let dir = spec_dir("run");
    let store = Store::new("spec-run");
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    let spec = write_spec(&dir, "run", &script, "conditions = { cache = \"cold\" }");
    let document = schema_document();
    let output = store.run(&["--json", "spec", "run", spec.to_str().unwrap()], "");
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    assert_matches(&document, "spec_run", &stdout(&output));
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(value["completed"], serde_json::json!(4));
    assert_eq!(listed_runs(&store), 4);
    let shown = store.run(&["show", "1"], "");
    assert!(stdout(&shown).contains("wall_time"), "{}", stdout(&shown));
    assert!(stdout(&shown).contains("spec_sha256"), "{}", stdout(&shown));
    assert!(stdout(&shown).contains("cache=cold"), "{}", stdout(&shown));
}

/// `--cell NAME` runs only that cell, with its whole grid of repeats, and records it at its place
/// in the grid: "qwen" is the second cell, so its runs say 2 and the first cell's are not made.
#[test]
fn spec_run_with_a_cell_records_only_that_cells_runs() {
    let dir = spec_dir("cell-run");
    let store = Store::new("spec-cell-run");
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    let spec = write_spec(&dir, "cell-run", &script, "");
    let document = schema_document();
    let path = spec.to_str().unwrap();
    let output = store.run(&["--json", "spec", "run", path, "--cell", "qwen"], "");
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    assert_matches(&document, "spec_run", &stdout(&output));
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(value["completed"], serde_json::json!(2));
    let cells: Vec<serde_json::Value> = value["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| run["cell"].clone())
        .collect();
    assert_eq!(cells, [serde_json::json!(2), serde_json::json!(2)]);
    assert_eq!(listed_runs(&store), 2);
}

/// `spec check --cell NAME` lists the chosen cell with its grid position, and counts only its runs.
#[test]
fn spec_check_with_a_cell_lists_only_that_cell() {
    let dir = spec_dir("cell-check");
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    let spec = write_spec(&dir, "cell-check", &script, "");
    let document = schema_document();
    let store = Store::new("spec-cell-check");
    let path = spec.to_str().unwrap();
    let output = store.run(&["--json", "spec", "check", path, "--cell", "qwen"], "");
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    assert_matches(&document, "spec_check", &stdout(&output));
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(value["cells"].as_array().map(Vec::len), Some(1));
    assert_eq!(value["cells"][0]["cell"], serde_json::json!(2));
    assert_eq!(value["recorded_runs"], serde_json::json!(2));
}

/// A name no cell has is refused with exit 2 and the names there are, for both commands and for a
/// background run; nothing is recorded and no job is started.
#[test]
fn a_cell_no_spec_has_is_refused_before_anything_runs() {
    let dir = spec_dir("cell-unknown");
    let store = Store::in_dir(&dir);
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    let spec = write_spec(&dir, "cell-unknown", &script, "");
    let document = schema_document();
    let path = spec.to_str().unwrap();
    for args in [
        &["--json", "spec", "run", path, "--cell", "nope"][..],
        &["--json", "spec", "check", path, "--cell", "nope"][..],
        &[
            "--json",
            "spec",
            "run",
            path,
            "--background",
            "--cell",
            "nope",
        ][..],
    ] {
        let refused = store.run(args, "");
        assert_eq!(code(&refused), Some(2), "{args:?}");
        assert!(stdout(&refused).is_empty(), "{args:?}");
        assert_matches(&document, "error", &stderr(&refused));
        let error = json_of(&stderr(&refused));
        assert_eq!(error["error"]["code"], "no_such_cell", "{args:?}");
        assert_eq!(
            error["error"]["known"],
            serde_json::json!(["devstral", "qwen"])
        );
    }
    assert_eq!(listed_runs(&store), 0);
}

/// A command that prints a run on each line (ADR dz8c) is recorded one run per line, with no
/// process time or memory, and its warm-up lines are not recorded.
#[cfg(unix)]
#[test]
fn spec_run_with_lines_records_a_run_for_each_line() {
    let dir = spec_dir("lines");
    let store = Store::new("spec-lines");
    let line = r#"{"measurement":"x","observations":[{"name":"ok","kind":"flag","value":true}]}"#;
    let script = dir.join("cases.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\nfor i in 1 2 3; do printf '%s\\n' '{line}'; done\n"),
    )
    .unwrap();
    let spec = write_spec(&dir, "lines", &script, "output = \"lines\"");
    let document = schema_document();
    let checked = store.run(&["--json", "spec", "check", spec.to_str().unwrap()], "");
    assert_eq!(code(&checked), Some(0), "{}", stderr(&checked));
    assert_matches(&document, "spec_check", &stdout(&checked));
    let value: serde_json::Value = serde_json::from_str(&stdout(&checked)).unwrap();
    assert_eq!(value["output"], "lines");
    assert!(
        value["recorded_runs"].is_null(),
        "the lines decide how many"
    );
    let text = store.run(&["spec", "check", spec.to_str().unwrap()], "");
    assert!(
        stdout(&text).contains("2 recorded executions, one run for each line"),
        "{}",
        stdout(&text)
    );
    let output = store.run(&["--json", "spec", "run", spec.to_str().unwrap()], "");
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    assert_matches(&document, "spec_run", &stdout(&output));
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(
        value["completed"],
        serde_json::json!(12),
        "2 cells, 2 runs each, 3 lines each"
    );
    assert_eq!(value["not_completed"], serde_json::json!(0));
    assert_eq!(listed_runs(&store), 12);
    let shown = store.run(&["show", "1"], "");
    assert!(!stdout(&shown).contains("wall_time"), "{}", stdout(&shown));
    assert!(stdout(&shown).contains("ok"), "{}", stdout(&shown));
    assert!(
        stderr(&output).is_empty()
            && value["progress_tail"]
                .to_string()
                .contains("line 3: completed"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn spec_check_refuses_lines_with_copies_a_run_service_http_or_a_prediction() {
    let dir = spec_dir("lines-refused");
    let store = Store::new("spec-lines-refused");
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    for (name, other) in [
        ("copies", "copies = 2"),
        (
            "service",
            "[service]\ncommand = ['server']\nready = \"http://127.0.0.1:1/\"\nready_timeout = \"1s\"\nlifetime = \"run\"",
        ),
        ("http", "http = { url = \"http://127.0.0.1:1/\" }"),
        (
            "prediction",
            "[[prediction]]\nname = \"estimate\"\nof = \"wall_time\"\ncommand = ['predict']\nvalue = \"/total\"\nunit = \"ms\"",
        ),
    ] {
        let spec = write_spec(&dir, name, &script, &format!("output = \"lines\"\n{other}"));
        let refused = store.run(&["--json", "spec", "check", spec.to_str().unwrap()], "");
        assert_eq!(code(&refused), Some(2), "{name}: {}", stderr(&refused));
        let error: serde_json::Value = serde_json::from_str(&stderr(&refused)).unwrap();
        assert_eq!(error["error"]["code"], "spec_invalid", "{name}: {error}");
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("output = \"lines\""), "{name}: {message}");
        assert!(message.contains(name), "{name}: {message}");
    }
}

#[test]
fn a_failing_command_is_recorded_as_not_completed_and_the_spec_still_finishes() {
    let dir = spec_dir("fails");
    let store = Store::new("spec-fails");
    let script = write_script(&dir, "bad", "not a run", 3);
    let spec = write_spec(&dir, "fails", &script, "");
    let output = store.run(&["--json", "spec", "run", spec.to_str().unwrap()], "");
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(value["completed"], serde_json::json!(0));
    assert_eq!(value["not_completed"], serde_json::json!(4));
    assert_eq!(listed_runs(&store), 4);
}

#[test]
fn spec_errors_have_their_own_codes_and_exit_2() {
    let dir = spec_dir("errors");
    let store = Store::new("spec-errors");
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    let spec = write_spec(&dir, "good", &script, "");
    let text = std::fs::read_to_string(&spec).unwrap();

    let bad_placeholder = dir.join("placeholder.toml");
    let naming_a_missing_parameter = text.replace(
        &format!("'{}'", script.display()),
        &format!("'{}', '{{missing}}'", script.display()),
    );
    std::fs::write(&bad_placeholder, naming_a_missing_parameter).unwrap();
    let placeholder = store.run(
        &["--json", "spec", "check", bad_placeholder.to_str().unwrap()],
        "",
    );
    assert_eq!(code(&placeholder), Some(2), "{}", stderr(&placeholder));
    assert!(
        stderr(&placeholder).contains("spec_placeholder"),
        "{}",
        stderr(&placeholder)
    );

    let too_large = dir.join("large.toml");
    let values: Vec<String> = (0..40).map(|i| i.to_string()).collect();
    let big = text.replace(
        "model = [\"devstral\", \"qwen\"]",
        &format!("a = [{v}]\nb = [{v}]\nc = [{v}]", v = values.join(",")),
    );
    std::fs::write(&too_large, big).unwrap();
    let large = store.run(
        &["--json", "spec", "check", too_large.to_str().unwrap()],
        "",
    );
    assert_eq!(code(&large), Some(2));
    assert!(
        stderr(&large).contains("spec_too_large"),
        "{}",
        stderr(&large)
    );

    // The string form of http was removed; the error names the table form (ADR 23x5).
    let string_form = dir.join("string-http.toml");
    std::fs::write(
        &string_form,
        text.replace("[grid]", "http = \"http://127.0.0.1:1/ready\"\n[grid]"),
    )
    .unwrap();
    let refused = store.run(
        &["--json", "spec", "check", string_form.to_str().unwrap()],
        "",
    );
    assert_eq!(code(&refused), Some(2));
    let error: serde_json::Value = serde_json::from_str(&stderr(&refused)).unwrap();
    assert_eq!(error["error"]["code"], "spec_invalid", "{error}");

    // A prediction of what this spec's runs never record is refused when the spec is read.
    let unpaired = dir.join("unpaired.toml");
    std::fs::write(
        &unpaired,
        text.replace(
            "[grid]",
            "[[prediction]]\nname = \"estimate\"\nof = \"service_peak_memory\"\ncommand = ['predict']\nvalue = \"/total\"\nunit = \"MiB\"\n[grid]",
        ),
    )
    .unwrap();
    let refused = store.run(&["--json", "spec", "check", unpaired.to_str().unwrap()], "");
    assert_eq!(code(&refused), Some(2));
    let error: serde_json::Value = serde_json::from_str(&stderr(&refused)).unwrap();
    assert_eq!(error["error"]["code"], "spec_invalid", "{error}");

    let missing = dir.join("missing.toml");
    let absent = store.run(&["--json", "spec", "run", missing.to_str().unwrap()], "");
    assert_eq!(code(&absent), Some(2));
    assert!(
        stderr(&absent).contains("spec_unreadable"),
        "{}",
        stderr(&absent)
    );
    assert_eq!(listed_runs(&store), 0);
}

#[test]
fn a_spec_whose_command_cannot_start_exits_1_and_keeps_what_ran_before() {
    let dir = spec_dir("missing-program");
    let store = Store::new("spec-missing-program");
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    let spec = write_spec(&dir, "missing", &script, "");
    let text = std::fs::read_to_string(&spec).unwrap();
    let broken = dir.join("broken.toml");
    std::fs::write(
        &broken,
        text.replace(
            &format!("'{}'", script.display()),
            "'poet-eval-no-such-program-here'",
        )
        .replace("['sh', ", "[")
        .replace("['cmd', '/C', ", "["),
    )
    .unwrap();
    let output = store.run(&["--json", "spec", "run", broken.to_str().unwrap()], "");
    assert_eq!(code(&output), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("command_not_started"),
        "{}",
        stderr(&output)
    );
}

// Known failure under Wine on Apple silicon (most runs): a client and a server in two Wine
// processes over loopback TCP crash in Rosetta ("invalid gdt selector index 5"). It passes
// against a server outside Wine, so it is the platform, not this code. Not verified on Windows.
#[test]
fn a_spec_with_a_url_records_request_times_and_peak_memory() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a local port");
    let url = format!("http://{}/ready", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        }
    });
    let dir = spec_dir("http");
    let store = Store::new("spec-http");
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    let spec = write_spec(
        &dir,
        "http",
        &script,
        &format!("http = {{ url = \"{url}\" }}"),
    );
    let output = store.run(&["--json", "spec", "run", spec.to_str().unwrap()], "");
    assert_eq!(
        code(&output),
        Some(0),
        "{}{}",
        stderr(&output),
        stdout(&output)
    );
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(
        value["completed"],
        serde_json::json!(4),
        "{}",
        stdout(&output)
    );
    let total = store.run(
        &[
            "summary",
            "--measurement",
            "cold-load",
            "--observation",
            "http_total",
        ],
        "",
    );
    assert_eq!(
        stdout(&total).matches("runs=2").count(),
        2,
        "{}",
        stdout(&total)
    );
    let memory = store.run(
        &[
            "summary",
            "--measurement",
            "cold-load",
            "--observation",
            "peak_memory",
        ],
        "",
    );
    assert!(stdout(&memory).contains("MiB"), "{}", stdout(&memory));
}

#[cfg(unix)]
mod services {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use super::*;

    /// Answers 200 once `ready_file` exists, and 503 before. Returns the URL to poll.
    fn serve_ready_when(ready_file: PathBuf) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local port");
        let url = format!("http://{}/health", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                let answer: &[u8] = if ready_file.exists() {
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                } else {
                    b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                };
                let _ = stream.write_all(answer);
            }
        });
        url
    }

    /// A URL on a local port that nothing listens on.
    fn closed_url() -> String {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        format!("http://127.0.0.1:{port}/health")
    }

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let file = dir.join(name);
        std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
        file
    }

    /// The process ids a script appended to a file, once there is at least `count` of them.
    fn pids(file: &Path, count: usize) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            let found: Vec<String> = text.lines().map(str::to_string).collect();
            if found.len() >= count {
                return found;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("fewer than {count} process ids in {}", file.display());
    }

    fn alive(pid: &str) -> bool {
        Command::new("kill")
            .args(["-0", pid])
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    fn all_gone(ids: &[String]) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if !ids.iter().any(|pid| alive(pid)) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    struct Setup {
        dir: SpecDir,
        store: Store,
        service_pids: PathBuf,
        spec: PathBuf,
    }

    /// A spec whose service takes half a second to be ready, and whose command is `command_body`.
    /// The service is slow to start (it writes its process id after 0.3 s, as a service does on a
    /// loaded machine), so a test that lets a later service be taken for ready by the ready file
    /// of an earlier one stops it before its id is written, and fails every time.
    fn setup(name: &str, command_body: &str, lifetime: &str, ready: Option<String>) -> Setup {
        let dir = spec_dir(name);
        let ready_file = dir.join("ready");
        let service_pids = dir.join("service-pids");
        let service = script(
            &dir,
            "service.sh",
            &format!(
                "sleep 0.3\necho $$ >> '{}'\nsleep 0.5\ntouch '{}'\nexec sleep 60",
                service_pids.display(),
                ready_file.display()
            ),
        );
        let command = script(&dir, "command.sh", command_body);
        let url = ready.unwrap_or_else(|| serve_ready_when(ready_file));
        let spec = dir.join("spec.toml");
        std::fs::write(
            &spec,
            format!(
                "spec = 1\nmeasurement = \"cold-load\"\ncommand = ['sh', '{}']\ntimeout = \"1m\"\nrepeat = 2\nwarmup = 1\n\n[service]\ncommand = ['sh', '{}']\nready = \"{url}\"\nready_timeout = \"1m\"\nlifetime = \"{lifetime}\"\n\n[grid]\nmodel = [\"devstral\", \"qwen\"]\n",
                command.display(),
                service.display()
            ),
        )
        .unwrap();
        Setup {
            dir,
            store: Store::new(name),
            service_pids,
            spec,
        }
    }

    #[test]
    fn a_service_is_waited_for_used_by_the_command_and_stopped() {
        // The command passes only when the service is ready, so it proves the wait. A cell's
        // command runs three times (a warm-up and two runs); the third clears the ready file, so
        // the next cell's service is ready only when it has touched the file itself.
        let command = format!(
            "d=\"$(dirname \"$0\")\"\ntest -f \"$d/ready\" || exit 9\necho x >> \"$d/runs\"\n\
             if [ \"$(wc -l < \"$d/runs\" | tr -d ' ')\" -ge 3 ]; then rm -f \"$d/ready\" \"$d/runs\"; fi\n\
             printf '%s' '{COLD_LOAD}'"
        );
        let setup = setup("service-e2e", &command, "cell", None);
        let output = setup
            .store
            .run(&["--json", "spec", "run", setup.spec.to_str().unwrap()], "");
        assert_eq!(code(&output), Some(0), "{}", stderr(&output));
        let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
        assert_eq!(
            value["completed"],
            serde_json::json!(4),
            "{}{}",
            stdout(&output),
            stderr(&output)
        );
        // One service per cell, each stopped when its cell ended.
        let ids = pids(&setup.service_pids, 2);
        assert_eq!(ids.len(), 2);
        assert!(all_gone(&ids), "a service was left running");
        let shown = setup.store.run(&["show", "1"], "");
        assert!(stdout(&shown).contains("service="), "{}", stdout(&shown));
    }

    #[test]
    fn a_run_lifetime_records_how_long_the_service_took_to_be_ready() {
        // Each run has its own service, so the command clears the ready file when it is done:
        // the next service is ready only when it has touched the file itself.
        let command = format!("printf '%s' '{COLD_LOAD}'\nrm -f \"$(dirname \"$0\")/ready\"");
        let setup = setup("service-run-lifetime", &command, "run", None);
        let output = setup
            .store
            .run(&["spec", "run", setup.spec.to_str().unwrap()], "");
        assert_eq!(code(&output), Some(0), "{}", stderr(&output));
        let summary = setup.store.run(
            &[
                "summary",
                "--measurement",
                "cold-load",
                "--observation",
                "service_ready",
            ],
            "",
        );
        assert_eq!(
            stdout(&summary).matches("runs=2").count(),
            2,
            "{}",
            stdout(&summary)
        );
        // A service per run, warm-up runs included: three per cell, two cells.
        let ids = pids(&setup.service_pids, 6);
        assert!(all_gone(&ids), "a service was left running");
    }

    /// Answers 200 to every request, and sends each request it read, head and body, to the test.
    fn serve_and_capture() -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local port");
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = sender.send(read_request(&mut stream));
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            }
        });
        (base, receiver)
    }

    /// The whole of one request: its head, and as many bytes of body as its Content-Length says,
    /// which may arrive after the head.
    fn read_request(stream: &mut std::net::TcpStream) -> String {
        let mut read = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let text = String::from_utf8_lossy(&read).into_owned();
            if let Some(end) = text.find("\r\n\r\n") {
                let length = text[..end]
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                if read.len() >= end + 4 + length {
                    return text;
                }
            }
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return String::from_utf8_lossy(&read).into_owned(),
                Ok(n) => read.extend_from_slice(&chunk[..n]),
            }
        }
    }

    /// The golden case of ADR 23x5: a service with a run lifetime and no command, a POST to it, and
    /// a predictor of the service's memory, read back with summary.
    #[test]
    fn a_spec_without_a_command_checks_a_prediction_of_the_memory_of_its_service() {
        let dir = spec_dir("predicted-service");
        let store = Store::new("predicted-service");
        let (base, requests) = serve_and_capture();
        let service = script(&dir, "service.sh", "exec sleep 60");
        let predictor = script(
            &dir,
            "predict.sh",
            "printf '%s' '{\"memory\": {\"total\": 1024}}'",
        );
        let spec = dir.join("spec.toml");
        std::fs::write(
            &spec,
            format!(
                "spec = 1\nmeasurement = \"server-memory\"\ntimeout = \"1m\"\nrepeat = 2\n\n[http]\nurl = \"{base}/v1/completions\"\nmethod = \"POST\"\nbody = '{{{{\"model\": \"{{model}}\"}}}}'\n\n[service]\ncommand = ['sh', '{}']\nready = \"{base}/health\"\nready_timeout = \"1m\"\nlifetime = \"run\"\n\n[[prediction]]\nname = \"memory_estimate\"\nof = \"service_peak_memory\"\ncommand = ['sh', '{}', '{{model}}']\nvalue = \"/memory/total\"\nunit = \"KiB\"\n\n[grid]\nmodel = [\"small\", \"large\"]\n",
                service.display(),
                predictor.display()
            ),
        )
        .unwrap();
        let checked = store.run(&["--json", "spec", "check", spec.to_str().unwrap()], "");
        assert_eq!(code(&checked), Some(0), "{}", stderr(&checked));
        let cells: serde_json::Value = serde_json::from_str(&stdout(&checked)).unwrap();
        assert_eq!(cells["cells"][0]["command"], serde_json::Value::Null);
        assert_eq!(
            cells["cells"][0]["predictions"]["memory_estimate"][2],
            "<redacted>"
        );

        let output = store.run(&["--json", "spec", "run", spec.to_str().unwrap()], "");
        assert_eq!(code(&output), Some(0), "{}", stderr(&output));
        let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
        assert_eq!(
            value["completed"],
            serde_json::json!(4),
            "{}",
            stderr(&output)
        );
        let posts: Vec<String> = requests
            .try_iter()
            .filter(|r| r.starts_with("POST "))
            .collect();
        assert_eq!(posts.len(), 4);
        assert!(
            posts[0].contains("{\"model\": \"small\"}")
                && posts[0]
                    .to_ascii_lowercase()
                    .contains("content-type: application/json"),
            "{}",
            posts[0]
        );

        let summary = store.run(
            &[
                "--json",
                "summary",
                "--measurement",
                "server-memory",
                "--observation",
                "memory_estimate",
            ],
            "",
        );
        assert_eq!(code(&summary), Some(0), "{}", stderr(&summary));
        let groups: serde_json::Value = serde_json::from_str(&stdout(&summary)).unwrap();
        for group in groups["summaries"][0]["groups"].as_array().unwrap() {
            assert_eq!(group["predicted"]["unit"], "MiB", "{group}");
            assert_eq!(group["predicted"]["count"], 2, "{group}");
        }
        let listed = store.run(&["--json", "list"], "");
        let runs: serde_json::Value = serde_json::from_str(&stdout(&listed)).unwrap();
        let run = &runs["runs"][0];
        let estimate = run["observations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["name"] == "memory_estimate")
            .expect("a predicted observation");
        assert_eq!(estimate["predicted"], 1.0, "1024 KiB is 1 MiB");
        assert!(estimate["measured"].as_f64().unwrap() > 0.0, "{estimate}");
        assert!(run["conditions"]["prediction.memory_estimate"]
            .as_str()
            .unwrap()
            .ends_with("small"));
    }

    #[test]
    fn a_service_that_never_answers_gives_not_completed_runs_and_is_stopped() {
        let command = format!("printf '%s' '{COLD_LOAD}'");
        let mut setup = setup("service-never", &command, "cell", Some(closed_url()));
        let text = std::fs::read_to_string(&setup.spec)
            .unwrap()
            .replace("ready_timeout = \"1m\"", "ready_timeout = \"1s\"");
        std::fs::write(&setup.spec, text).unwrap();
        setup.store = Store::new("service-never");
        let output = setup
            .store
            .run(&["--json", "spec", "run", setup.spec.to_str().unwrap()], "");
        assert_eq!(code(&output), Some(0), "{}", stderr(&output));
        let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
        assert_eq!(
            value["not_completed"],
            serde_json::json!(4),
            "{}",
            stdout(&output)
        );
        assert!(
            stderr(&output).is_empty()
                && value["progress_tail"]
                    .to_string()
                    .contains("not ready after 1 s"),
            "{}",
            stderr(&output)
        );
        assert!(
            all_gone(&pids(&setup.service_pids, 2)),
            "a service was left running"
        );
        assert_eq!(listed_runs(&setup.store), 4);
    }

    #[test]
    fn a_service_program_that_is_missing_exits_1_with_its_own_code() {
        let command = format!("printf '%s' '{COLD_LOAD}'");
        let setup = setup("service-missing", &command, "cell", None);
        let text = std::fs::read_to_string(&setup.spec).unwrap();
        let broken = text.replacen(
            "command = ['sh', '",
            "command = ['poet-eval-no-such-program-here', '",
            2,
        );
        let broken = broken.replacen(
            "command = ['poet-eval-no-such-program-here', '",
            "command = ['sh', '",
            1,
        );
        std::fs::write(&setup.spec, broken).unwrap();
        let output = setup
            .store
            .run(&["--json", "spec", "run", setup.spec.to_str().unwrap()], "");
        assert_eq!(code(&output), Some(1), "{}", stderr(&output));
        assert!(
            stderr(&output).contains("service_not_started"),
            "{}",
            stderr(&output)
        );
    }

    /// Starts `poet-eval` with the arguments and returns it running.
    fn start(store: &Store, args: &[&str]) -> std::process::Child {
        Command::new(env!("CARGO_BIN_EXE_poet-eval"))
            .arg("--db")
            .arg(&store.path)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start poet-eval")
    }

    /// Waits for the process to end, and returns its output. Fails if it does not end in time.
    fn finish(mut child: std::process::Child) -> std::process::Output {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if child.try_wait().unwrap().is_some() {
                return child.wait_with_output().unwrap();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = child.kill();
        panic!("poet-eval did not end after the interruption");
    }

    fn interrupt(child: &std::process::Child) {
        let status = Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn ctrl_c_stops_the_command_and_the_service_and_exits_130() {
        let setup = setup("service-ctrl-c", "", "cell", None);
        let command_pids = setup.dir.join("command-pids");
        // The command records its id, then runs for a minute.
        script(
            &setup.dir,
            "command.sh",
            &format!("echo $$ >> '{}'\nsleep 60", command_pids.display()),
        );
        let child = start(&setup.store, &["spec", "run", setup.spec.to_str().unwrap()]);
        let command = pids(&command_pids, 1);
        let service = pids(&setup.service_pids, 1);
        assert!(alive(&command[0]) && alive(&service[0]));
        interrupt(&child);
        let output = finish(child);
        assert_eq!(code(&output), Some(130), "{}", stderr(&output));
        assert!(
            stderr(&output).contains("interrupted"),
            "{}",
            stderr(&output)
        );
        assert!(all_gone(&command), "the command outlived the interruption");
        assert!(all_gone(&service), "the service outlived the interruption");
    }

    #[test]
    fn ctrl_c_stops_the_command_of_run_and_exits_130() {
        let store = Store::new("run-ctrl-c");
        let dir = spec_dir("run-ctrl-c");
        let pid_file = dir.join("pids");
        let body = format!("echo $$ >> '{}'\nsleep 60", pid_file.display());
        let command = script(&dir, "command.sh", &body);
        let child = start(&store, &["run", "--", "sh", command.to_str().unwrap()]);
        let ids = pids(&pid_file, 1);
        interrupt(&child);
        let output = finish(child);
        assert_eq!(code(&output), Some(130), "{}", stderr(&output));
        assert!(all_gone(&ids), "the command outlived the interruption");
        assert_eq!(listed_runs(&store), 0);
    }
}

#[test]
fn every_observation_a_spec_run_records_is_listed_by_the_schema() {
    let document = schema_document();
    let listed: Vec<String> = document["observations"]["recorded"]
        .as_array()
        .expect("the schema lists the recorded observations")
        .iter()
        .map(|entry| entry["name"].as_str().unwrap().to_string())
        .collect();
    for entry in document["observations"]["recorded"].as_array().unwrap() {
        for field in ["name", "kind", "better", "recorded", "copies"] {
            assert!(entry[field].is_string(), "{entry} has no {field}");
        }
        assert!(
            ["with", "without", "both"].contains(&entry["copies"].as_str().unwrap()),
            "{entry}"
        );
    }
    let suffixes: Vec<String> = document["observations"]["combined"]
        .as_array()
        .expect("the schema lists how the copies' numbers are combined")
        .iter()
        .map(|entry| entry["suffix"].as_str().unwrap().to_string())
        .collect();
    assert!(!suffixes.is_empty());
    let dir = spec_dir("observations");
    let store = Store::new("spec-observations");
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    let spec = write_spec(&dir, "obs", &script, "");
    let output = store.run(&["spec", "run", spec.to_str().unwrap()], "");
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    let listed_runs = store.run(&["--json", "list"], "");
    let value: serde_json::Value = serde_json::from_str(&stdout(&listed_runs)).unwrap();
    let mut seen = 0;
    for run in value["runs"].as_array().unwrap() {
        for observation in run["observations"].as_array().unwrap() {
            let name = observation["name"].as_str().unwrap();
            // The command's own observation is not the runner's.
            if name != "prompt_ms" {
                assert!(
                    listed.iter().any(|l| l == name),
                    "{name} is not listed by the schema"
                );
                seen += 1;
            }
        }
    }
    assert!(seen > 0, "a spec run records observations of its own");

    // With copies, every observation is listed, or is a number of the copies, combined.
    let store = Store::new("spec-observations-copies");
    let spec = write_spec(&dir, "obs-copies", &script, "copies = 2");
    let output = store.run(&["spec", "run", spec.to_str().unwrap()], "");
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    let listed_runs = store.run(&["--json", "list"], "");
    let value: serde_json::Value = serde_json::from_str(&stdout(&listed_runs)).unwrap();
    let mut combined = 0;
    for run in value["runs"].as_array().unwrap() {
        for observation in run["observations"].as_array().unwrap() {
            let name = observation["name"].as_str().unwrap();
            if suffixes
                .iter()
                .any(|suffix| name == format!("prompt_ms{suffix}"))
            {
                combined += 1;
            } else {
                assert!(
                    listed.iter().any(|l| l == name),
                    "{name} is not listed by the schema"
                );
            }
        }
    }
    assert_eq!(combined, 4 * suffixes.len(), "each run combines prompt_ms");
}

/// The output of a tool that prints JSON of its own, read by `[[observe]]` (ADR dz8c).
const TOOL_JSON: &str = r#"{"memory":{"peak":12.5},"ok":true,"tool":{"version":"1.2"}}"#;

const OBSERVE: &str = "[[observe]]\nname = \"peak\"\npointer = \"/memory/peak\"\nunit = \"MiB\"\nbetter = \"lower\"\n[[observe]]\nname = \"ok\"\npointer = \"/ok\"\nkind = \"flag\"\n[[observe]]\nname = \"tool_version\"\npointer = \"/tool/version\"\nkind = \"text\"\n";

#[test]
fn a_spec_with_copies_and_observe_is_checked_and_run_and_its_json_matches_the_schema() {
    let dir = spec_dir("copies-observe");
    let store = Store::new("spec-copies-observe");
    let script = write_script(&dir, "tool", TOOL_JSON, 0);
    let spec = write_spec(&dir, "copies", &script, &format!("copies = 3\n{OBSERVE}"));
    let document = schema_document();

    let checked = store.run(&["--json", "spec", "check", spec.to_str().unwrap()], "");
    assert_eq!(code(&checked), Some(0), "{}", stderr(&checked));
    assert_matches(&document, "spec_check", &stdout(&checked));
    let value: serde_json::Value = serde_json::from_str(&stdout(&checked)).unwrap();
    assert_eq!(value["cells"][0]["copies"], serde_json::json!(3));
    let text = store.run(&["spec", "check", spec.to_str().unwrap()], "");
    assert!(stdout(&text).contains("copies 3"), "{}", stdout(&text));

    let ran = store.run(&["--json", "spec", "run", spec.to_str().unwrap()], "");
    assert_eq!(code(&ran), Some(0), "{}", stderr(&ran));
    assert_matches(&document, "spec_run", &stdout(&ran));
    let value: serde_json::Value = serde_json::from_str(&stdout(&ran)).unwrap();
    assert_eq!(value["completed"], serde_json::json!(4), "{value}");
    assert_eq!(listed_runs(&store), 4, "one run per repetition");

    let shown = store.run(&["--json", "show", "1"], "");
    assert_matches(&document, "show", &stdout(&shown));
    let run: serde_json::Value = serde_json::from_str(&stdout(&shown)).unwrap();
    let names: Vec<&str> = run["observations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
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
    let value_of = |name: &str| {
        run["observations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["name"] == name)
            .unwrap()["value"]
            .clone()
    };
    assert_eq!(value_of("peak_sum"), serde_json::json!(37.5));
    assert_eq!(value_of("copies_passed"), serde_json::json!(3.0));
    assert_eq!(run["conditions"]["copies"], "3");

    let summary = store.run(
        &[
            "--json",
            "summary",
            "--measurement",
            "cold-load",
            "--observation",
            "peak_max",
        ],
        "",
    );
    assert_eq!(code(&summary), Some(0), "{}", stderr(&summary));
    assert_matches(&document, "summary", &stdout(&summary));
}

#[test]
fn a_spec_with_observe_alone_reads_the_commands_json_and_fails_on_a_renamed_field() {
    let dir = spec_dir("observe");
    let store = Store::new("spec-observe");
    let script = write_script(&dir, "tool", TOOL_JSON, 0);
    let spec = write_spec(&dir, "observe", &script, OBSERVE);
    let ran = store.run(&["--json", "spec", "run", spec.to_str().unwrap()], "");
    assert_eq!(code(&ran), Some(0), "{}", stderr(&ran));
    let value: serde_json::Value = serde_json::from_str(&stdout(&ran)).unwrap();
    assert_eq!(value["completed"], serde_json::json!(4), "{value}");
    let shown = store.run(&["show", "1"], "");
    for expected in [
        "peak=12.5 MiB",
        "ok=pass",
        "tool_version=\"1.2\"",
        "peak_memory",
    ] {
        assert!(
            stdout(&shown).contains(expected),
            "{expected}: {}",
            stdout(&shown)
        );
    }

    let renamed = dir.join("renamed.toml");
    std::fs::write(
        &renamed,
        std::fs::read_to_string(&spec)
            .unwrap()
            .replace("/memory/peak", "/memory/peak_mib"),
    )
    .unwrap();
    let ran = store.run(&["--json", "spec", "run", renamed.to_str().unwrap()], "");
    assert_eq!(code(&ran), Some(0), "{}", stderr(&ran));
    let value: serde_json::Value = serde_json::from_str(&stdout(&ran)).unwrap();
    assert_eq!(value["not_completed"], serde_json::json!(4), "{value}");
    assert!(
        stderr(&ran).is_empty()
            && value["progress_tail"]
                .to_string()
                .contains("'/memory/peak_mib' found nothing"),
        "{}",
        stderr(&ran)
    );
}

#[test]
fn copies_and_observe_entries_that_are_not_valid_are_refused_with_spec_invalid() {
    let dir = spec_dir("copies-invalid");
    let store = Store::new("spec-copies-invalid");
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    for (name, extra) in [
        ("zero", "copies = 0".to_string()),
        ("too-many", "copies = 65".to_string()),
        (
            "with-http",
            "copies = 2\nhttp = { url = \"http://127.0.0.1:1/x\" }".to_string(),
        ),
        ("pointer", OBSERVE.replace("/ok", "ok")),
        (
            "unit-on-flag",
            OBSERVE.replace("kind = \"flag\"", "kind = \"flag\"\nunit = \"x\""),
        ),
        ("no-unit", OBSERVE.replace("unit = \"MiB\"\n", "")),
        (
            "runner-name",
            OBSERVE.replace("name = \"peak\"", "name = \"wall_time\""),
        ),
        (
            "combined-name",
            format!(
                "copies = 2\n{}",
                OBSERVE.replace("name = \"peak\"", "name = \"copy_time\"")
            ),
        ),
    ] {
        let spec = write_spec(&dir, name, &script, &extra);
        let refused = store.run(&["--json", "spec", "check", spec.to_str().unwrap()], "");
        assert_eq!(code(&refused), Some(2), "{name}: {}", stderr(&refused));
        let error: serde_json::Value = serde_json::from_str(&stderr(&refused)).unwrap();
        assert_eq!(error["error"]["code"], "spec_invalid", "{name}: {error}");
    }
    // Both forms of copies: the grid of write_spec gains a parameter named copies.
    let spec = write_spec(&dir, "both", &script, "copies = 2");
    let both = dir.join("both-forms.toml");
    std::fs::write(
        &both,
        std::fs::read_to_string(&spec).unwrap() + "copies = [1, 2]\n",
    )
    .unwrap();
    let refused = store.run(&["--json", "spec", "check", both.to_str().unwrap()], "");
    assert_eq!(code(&refused), Some(2));
    let error: serde_json::Value = serde_json::from_str(&stderr(&refused)).unwrap();
    assert_eq!(error["error"]["code"], "spec_invalid", "{error}");
    assert_eq!(listed_runs(&store), 0);
}

#[test]
fn a_gridless_spec_summarises_its_repeats_as_one_group() {
    let dir = spec_dir("gridless");
    let store = Store::new("gridless");
    let command = spec_command(&write_script(&dir, "ok", "", 0));
    let path = dir.join("repeat.toml");
    let text = format!(
        "spec = 1\nmeasurement = 'solo'\ncommand = {command}\ntimeout = '1m'\nrepeat = 3\noutput = 'none'\n"
    );
    std::fs::write(&path, text).unwrap();
    let batch = spec_batch(&store, &path);
    let answer = store.run(
        &[
            "--json",
            "summary",
            "--measurement",
            "solo",
            "--batch",
            &batch,
            "--observation",
            "wall_time",
        ],
        "",
    );
    assert_eq!(code(&answer), Some(0), "{}", stderr(&answer));
    let json = json_of(&stdout(&answer));
    let groups = json["summaries"][0]["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0]["group"], "solo");
    assert_eq!(groups[0]["not_completed"], 0);
    assert_eq!(groups[0]["number"]["count"], 3);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_spec_run_is_one_batch_that_report_and_list_select() {
    let dir = spec_dir("batch");
    let store = Store::new("batch");
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    let spec = write_spec(&dir, "batch", &script, "");
    let first = spec_batch(&store, &spec);
    let second = spec_batch(&store, &spec);
    assert_ne!(first, second);
    let listed = |batch: &str| {
        let out = store.run(&["--json", "list", "--batch", batch], "");
        assert_eq!(code(&out), Some(0), "{}", stderr(&out));
        json_of(&stdout(&out))["runs"].as_array().unwrap().len()
    };
    assert_eq!(listed(&first), 4);
    assert_eq!(listed("last"), 4);
    assert_eq!(listed_runs(&store), 8);

    let report = store.run(
        &[
            "--json",
            "report",
            "--measurement",
            "cold-load",
            "--observation",
            "wall_time",
            "--baseline",
            "devstral",
            "--batch",
            "last",
        ],
        "",
    );
    assert_eq!(code(&report), Some(0), "{}", stderr(&report));
    assert_matches(&schema_document(), "report", &stdout(&report));
    let rows = json_of(&stdout(&report))["rows"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["group"]["runs"], 2, "only the last batch");
    assert!(rows[0]["percent"].is_null(), "the baseline");
    assert!(rows[1]["percent"].is_number());

    let markdown = store.run(
        &[
            "report",
            "--measurement",
            "cold-load",
            "--observation",
            "wall_time",
            "--baseline",
            "devstral",
            "--markdown",
        ],
        "",
    );
    let text = stdout(&markdown);
    assert!(
        text.starts_with("| Group | n | Median | Range | Unit | Against devstral | Drift |"),
        "{text}"
    );
    assert!(text.contains("| devstral | 4 |"), "{text}");
    assert!(text.contains("| baseline |"), "{text}");

    let missing = store.run(
        &[
            "--json",
            "report",
            "--measurement",
            "cold-load",
            "--observation",
            "wall_time",
            "--baseline",
            "nope",
        ],
        "",
    );
    assert_eq!(code(&missing), Some(2));
    let none = store.run(
        &[
            "--json",
            "list",
            "--measurement",
            "other",
            "--batch",
            "last",
        ],
        "",
    );
    assert_eq!(code(&none), Some(2));
    assert!(stderr(&none).contains("\"no_batch\""), "{}", stderr(&none));
}

#[cfg(unix)]
#[test]
fn setup_prepare_and_cleanup_are_not_timed_and_a_failing_setup_records_nothing() {
    let dir = spec_dir("steps");
    let store = Store::new("steps");
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    let marks = dir.join("marks");
    let spec = write_spec(
        &dir,
        "steps",
        &script,
        &format!(
            "setup = ['sh', '-c', 'echo setup >> {m}']\nprepare = ['sh', '-c', 'sleep 0.3; echo prepare >> {m}']\ncleanup = ['sh', '-c', 'sleep 0.3; echo cleanup >> {m}']\norder = 'interleaved'",
            m = marks.display()
        ),
    );
    spec_batch(&store, &spec);
    let lines = std::fs::read_to_string(&marks).unwrap();
    assert_eq!(lines.lines().filter(|l| *l == "setup").count(), 1);
    assert_eq!(
        lines.lines().filter(|l| *l == "prepare").count(),
        6,
        "warm-up runs too"
    );
    assert_eq!(lines.lines().filter(|l| *l == "cleanup").count(), 6);
    let listed = store.run(&["--json", "list"], "");
    for run in json_of(&stdout(&listed))["runs"].as_array().unwrap() {
        let wall = run["observations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["name"] == "wall_time")
            .unwrap()["value"]
            .as_f64()
            .unwrap();
        assert!(wall < 300.0, "the steps are not timed: {wall} ms");
        assert_eq!(run["conditions"]["order"], "interleaved");
        assert!(run["conditions"]["cpus"].is_string(), "{run}");
    }

    let failing = write_spec(&dir, "failing", &script, "setup = ['sh', '-c', 'exit 4']");
    let before = listed_runs(&store);
    let ran = store.run(&["--json", "spec", "run", failing.to_str().unwrap()], "");
    assert_eq!(code(&ran), Some(1));
    assert!(
        stderr(&ran).contains("\"setup_failed\""),
        "{}",
        stderr(&ran)
    );
    assert_eq!(listed_runs(&store), before, "nothing recorded");
}

#[test]
fn spec_check_and_run_and_paired_compare_surface_structured_diagnostics_and_recovery() {
    let store = Store::new("diagnostics-and-recovery");
    let dir = store.path.parent().unwrap();

    // Spec placeholder error includes field path, known grid parameters, and recovery hint.
    let spec_path = dir.join("bad_placeholder.toml");
    std::fs::write(
        &spec_path,
        "spec = 1\nmeasurement = \"m\"\ncommand = [\"echo\", \"{typo}\"]\ntimeout = \"5s\"\nrepeat = 1\n[grid]\nmodel = [\"a\"]\n",
    )
    .unwrap();
    let checked = store.run(
        &["--json", "spec", "check", spec_path.to_str().unwrap()],
        "",
    );
    assert_eq!(code(&checked), Some(2), "{}", stdout(&checked));
    let err_doc = json_of(&stderr(&checked));
    assert_matches(&schema_document(), "error", &stderr(&checked));
    assert_eq!(err_doc["error"]["code"], "spec_placeholder");
    assert_eq!(err_doc["error"]["known"], serde_json::json!(["model"]));
    assert!(
        err_doc["error"]["message"]
            .as_str()
            .unwrap()
            .contains("command[1]"),
        "{err_doc}"
    );
    assert!(
        err_doc["error"]["recovery"]
            .as_str()
            .unwrap()
            .contains("grid"),
        "{err_doc}"
    );

    // `poet-eval run` distinguishes empty stdout from non-JSON stdout.
    let empty_run = store.run(&["--json", "run", "--", "true"], "");
    assert_eq!(code(&empty_run), Some(1), "{}", stdout(&empty_run));
    let empty_err = json_of(&stderr(&empty_run));
    assert!(
        empty_err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("standard output was empty"),
        "{empty_err}"
    );
    assert!(empty_err["error"]["recovery"].is_string());

    let non_json_run = store.run(&["--json", "run", "--", "echo", "not json"], "");
    assert_eq!(code(&non_json_run), Some(1), "{}", stdout(&non_json_run));
    let non_json_err = json_of(&stderr(&non_json_run));
    assert!(
        non_json_err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("malformed run"),
        "{non_json_err}"
    );
    assert!(
        !non_json_err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("standard output was empty"),
        "{non_json_err}"
    );

    // Paired compare on a flag observation returns `not_numeric`.
    for (group, session, val) in [("a", "s1", true), ("b", "s1", false)] {
        let run = format!(
            r#"{{"measurement":"pair-flag","group":"{group}","observations":[{{"name":"ok","kind":"flag","value":{val}}}]}}"#
        );
        let rec = store.run(
            &["record", "--condition", &format!("session={session}")],
            &run,
        );
        assert_eq!(code(&rec), Some(0), "{}", stderr(&rec));
    }
    let non_numeric = store.run(
        &[
            "--json",
            "compare",
            "--measurement",
            "pair-flag",
            "--observation",
            "ok",
            "--a",
            "a",
            "--b",
            "b",
            "--pair-by",
            "session",
        ],
        "",
    );
    assert_eq!(code(&non_numeric), Some(2), "{}", stdout(&non_numeric));
    assert_eq!(
        json_of(&stderr(&non_numeric))["error"]["code"],
        "not_numeric"
    );

    // Paired compare with disjoint sessions returns no_shared_pairs.
    for (group, session, val) in [("a", "s1", 10.0), ("b", "s2", 20.0)] {
        let run = format!(
            r#"{{"measurement":"pair-disjoint","group":"{group}","observations":[{{"name":"latency","kind":"number","value":{val},"unit":"ms","better":"lower"}}]}}"#
        );
        let rec = store.run(
            &["record", "--condition", &format!("session={session}")],
            &run,
        );
        assert_eq!(code(&rec), Some(0), "{}", stderr(&rec));
    }
    let no_shared = store.run(
        &[
            "--json",
            "compare",
            "--measurement",
            "pair-disjoint",
            "--observation",
            "latency",
            "--a",
            "a",
            "--b",
            "b",
            "--pair-by",
            "session",
        ],
        "",
    );
    assert_eq!(code(&no_shared), Some(2), "{}", stdout(&no_shared));
    let no_shared_err = json_of(&stderr(&no_shared));
    assert_eq!(no_shared_err["error"]["code"], "no_shared_pairs");
    assert!(no_shared_err["error"]["recovery"].is_string());
}
