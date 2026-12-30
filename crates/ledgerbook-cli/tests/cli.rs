//! End-to-end tests of the `ledgerbook` binary against a real store file.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

struct Store {
    path: PathBuf,
    _dir: Option<tempfile::TempDir>,
}

impl Store {
    fn new(name: &str) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(&format!("ledgerbook-cli-{name}-"))
            .tempdir()
            .expect("create temp dir");
        let path = dir.path().join(format!("{name}.db"));
        Store {
            path,
            _dir: Some(dir),
        }
    }

    /// A store in the test's own folder, so the jobs a background run writes beside it are that
    /// test's alone.
    fn in_dir(dir: &std::path::Path) -> Self {
        Store {
            path: dir.join("store.db"),
            _dir: None,
        }
    }

    fn at(path: PathBuf) -> Self {
        Store { path, _dir: None }
    }

    fn run(&self, args: &[&str], stdin: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ledgerbook"))
            .arg("--db")
            .arg(&self.path)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start ledgerbook");
        if let Some(mut input) = child.stdin.take() {
            input.write_all(stdin.as_bytes()).expect("write stdin");
        }
        child.wait_with_output().expect("wait for ledgerbook")
    }

    /// Records one run with a `prompt_ms` observation and returns its id.
    fn record_ms(&self, measurement: &str, group: &str, value: f64) -> String {
        let run = format!(
            r#"{{"measurement":"{measurement}","group":"{group}","observations":[{{"name":"prompt_ms","kind":"number","value":{value},"unit":"ms","better":"lower"}}]}}"#
        );
        let output = self.run(&["record"], &run);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .trim()
            .trim_start_matches("recorded run ")
            .to_string()
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        if self._dir.is_none() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn code(output: &Output) -> Option<i32> {
    output.status.code()
}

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

impl Store {
    /// Records one run of `measurement` with a `prompt_ms` observation and `passed`.
    fn record_with_completed(&self, group: &str, value: f64, passed: bool) {
        let run = format!(
            r#"{{"measurement":"m","group":"{group}","observations":[{{"name":"prompt_ms","kind":"number","value":{value},"unit":"ms","better":"lower"}},{{"name":"completed","kind":"flag","value":{passed}}}]}}"#
        );
        let output = self.run(&["record"], &run);
        assert!(output.status.success(), "{}", stderr(&output));
    }

    fn summary_of(&self, observation: &str, extra: &[&str]) -> Output {
        let mut args = vec![
            "--json",
            "summary",
            "--measurement",
            "m",
            "--observation",
            observation,
        ];
        args.extend_from_slice(extra);
        self.run(&args, "")
    }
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

/// A user's machine for the workspace tests: a home directory, and folders to work in.
struct Machine {
    _dir: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
}

impl Machine {
    fn new(name: &str) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(&format!("ledgerbook-{name}-"))
            .tempdir()
            .expect("create temp dir");
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        Machine {
            home: root.join("home"),
            root,
            _dir: dir,
        }
    }

    /// A folder under the machine's root, created. Not under home, so no `.git` of home applies.
    fn folder(&self, path: &str) -> PathBuf {
        let dir = self.root.join(path);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Runs ledgerbook with no `--db`, from `folder`, with this machine's home directory.
    fn run(&self, folder: &std::path::Path, args: &[&str], stdin: &str) -> Output {
        let mut child = self
            .command(folder, args)
            .spawn()
            .expect("start ledgerbook");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(stdin.as_bytes())
            .expect("write stdin");
        child.wait_with_output().expect("wait for ledgerbook")
    }

    fn command(&self, folder: &std::path::Path, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ledgerbook"));
        command
            .args(args)
            .current_dir(folder)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env_remove("LEDGERBOOK_DB")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// The workspaces of this machine, as workroom keeps them.
    fn room(&self) -> workroom::Workroom<workroom_fs::FsRegistry, workroom_fs::FsDirectories> {
        workroom_fs::workroom(&workroom_fs::Place {
            home: self.home.clone(),
            real_home: self.home.clone(),
            working_dir: self.root.clone(),
        })
    }

    /// Creates the workspace `name` for `folder`, as `workroom init` does.
    fn init(&self, folder: &std::path::Path, name: &str) {
        self.room()
            .create(name, folder, false)
            .expect("create the workspace");
    }

    /// The names of the workspace folders.
    fn workspaces(&self) -> Vec<String> {
        let root = self.home.join(".chrysopoet").join("workspaces");
        let mut names: Vec<String> = match std::fs::read_dir(root) {
            Ok(listing) => listing
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| name != ".registry.lock")
                .collect(),
            Err(_) => Vec::new(),
        };
        names.sort();
        names
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const FLAG_RUN: &str =
    r#"{"measurement":"m","group":"g","observations":[{"name":"x","kind":"flag","value":true}]}"#;

#[test]
#[cfg(unix)]
fn an_unusable_destination_never_launches_the_command() {
    let m = Machine::new("preflight");
    let folder = m.folder("project");
    let cmd = ["run", "--", "sh", "-c", "touch launched"];
    assert!(!m.run(&folder, &cmd, "").status.success());
    assert!(!folder.join("launched").exists());
    let result = m.run(
        &folder,
        &["--db", ".", "run", "--", "sh", "-c", "touch launched"],
        "",
    );
    assert!(!result.status.success());
    assert!(!folder.join("launched").exists());
    m.init(&folder, "app");
    let location = m.run(&folder, &["--json", "store"], "");
    let value = json_of(&stdout(&location));
    assert_eq!(value["workspace"], "app");
    assert_eq!(value["exists"], false);
    assert!(!m
        .home
        .join(".chrysopoet/workspaces/app/ledgerbook")
        .exists());
}

#[test]
fn missing_batches_only_search_registered_workspaces() {
    let m = Machine::new("batch-location");
    let local = m.folder("local");
    m.init(&local, "local");
    assert!(m.run(&local, &["record"], FLAG_RUN).status.success());
    let run = r#"{"measurement":"m","conditions":{"batch":"shared"},"observations":[{"name":"x","kind":"flag","value":true}]}"#;
    for name in ["one", "two", "broken", "empty"] {
        let dir = m.folder(name);
        m.init(&dir, name);
        if name != "empty" {
            assert!(m.run(&dir, &["record"], run).status.success());
        }
    }
    let root = m.home.join(".chrysopoet/workspaces");
    let file = |name: &str| root.join(name).join("ledgerbook/ledgerbook.db");
    std::fs::write(file("broken"), b"unreadable").unwrap();
    std::fs::create_dir_all(file("unregistered").parent().unwrap()).unwrap();
    std::fs::copy(file("one"), file("unregistered")).unwrap();
    let before = std::fs::read(file("one")).unwrap();
    let result = m.run(&local, &["--json", "list", "--batch", "shared"], "");
    assert_eq!(code(&result), Some(2), "{}", stderr(&result));
    let error = json_of(&stderr(&result))["error"].clone();
    assert_eq!(error["code"], "no_batch");
    assert_eq!(error["workspaces"].as_array().unwrap().len(), 2);
    assert_eq!(error["workspaces"][0]["name"], "one");
    assert_eq!(error["workspaces"][1]["name"], "two");
    assert_eq!(before, std::fs::read(file("one")).unwrap());
    assert!(!root.join("empty/ledgerbook").exists());
    let standalone = m.run(
        &local,
        &[
            "--db",
            file("local").to_str().unwrap(),
            "--json",
            "list",
            "--batch",
            "shared",
        ],
        "",
    );
    assert_eq!(
        json_of(&stderr(&standalone))["error"]["workspaces"],
        serde_json::json!([])
    );
}

#[test]
fn inspection_leaves_missing_and_empty_files_alone() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("missing/db"));
    for args in [
        &["list"][..],
        &["show", "1"],
        &["measurement", "list"],
        &["summary", "--measurement", "m"],
        &["report", "--measurement", "m", "--observation", "x"],
        &[
            "compare",
            "--measurement",
            "m",
            "--observation",
            "x",
            "--a",
            "a",
            "--b",
            "b",
        ],
        &["status"],
    ] {
        let result = store.run(args, "");
        assert_eq!(code(&result), Some(1), "{args:?} {}", stderr(&result));
        assert!(!dir.path().join("missing").exists());
    }
    std::fs::create_dir(dir.path().join("missing")).unwrap();
    std::fs::write(&store.path, []).unwrap();
    let result = store.run(&["--json", "list"], "");
    assert_eq!(
        json_of(&stderr(&result))["error"]["code"],
        "store_schema_unsupported"
    );
    assert_eq!(std::fs::metadata(&store.path).unwrap().len(), 0);
}

#[test]
fn a_workspace_stores_its_data_in_the_home_directory_under_its_name() {
    let machine = Machine::new("home-store");
    let folder = machine.folder("projects/anvil");
    machine.init(&folder, "anvil");

    let recorded = machine.run(&folder, &["record"], FLAG_RUN);
    assert_eq!(code(&recorded), Some(0), "{}", stderr(&recorded));
    let file = machine
        .home
        .join(".chrysopoet/workspaces/anvil/ledgerbook/ledgerbook.db");
    assert!(file.is_file(), "no store at {}", file.display());
    assert!(
        !folder.join("ledgerbook.db").exists(),
        "nothing is written in the workspace"
    );
    let below = machine.folder("projects/anvil/src");
    assert!(stdout(&machine.run(&below, &["list"], "")).contains("x=pass"));
}

#[test]
fn without_a_workspace_commands_say_to_run_workroom_init_and_create_nothing() {
    let machine = Machine::new("no-workspace");
    let folder = machine.folder("projects/anvil");
    for args in [&["record"][..], &["list"], &["show", "1"]] {
        let refused = machine.run(&folder, args, "y\nmine\n");
        assert_eq!(code(&refused), Some(2), "{args:?}");
        assert!(
            stderr(&refused).contains("run `workroom init` to create one, or use --db"),
            "{}",
            stderr(&refused)
        );
        assert_eq!(stderr(&refused).lines().count(), 1, "nothing is asked");
    }
    assert!(machine.workspaces().is_empty());
    assert!(
        !machine.home.join(".chrysopoet").exists(),
        "a refused command creates nothing"
    );
    let as_json = machine.run(&folder, &["--json", "list"], "");
    assert_eq!(json_of(&stderr(&as_json))["error"]["code"], "no_workspace");
}

#[test]
fn db_still_overrides_the_workspace_without_one() {
    let machine = Machine::new("db-override");
    let folder = machine.folder("projects/anvil");
    let file = machine.root.join("elsewhere").join("my.db");
    let file_arg = file.to_string_lossy().into_owned();
    let recorded = machine.run(&folder, &["--db", &file_arg, "record"], FLAG_RUN);
    assert_eq!(code(&recorded), Some(0), "{}", stderr(&recorded));
    assert!(file.is_file());
    assert!(machine.workspaces().is_empty());
}

#[test]
fn a_workspace_renamed_with_workroom_keeps_ledgerbooks_data() {
    let machine = Machine::new("renamed");
    let folder = machine.folder("projects/anvil");
    machine.init(&folder, "anvil");
    assert_eq!(code(&machine.run(&folder, &["record"], FLAG_RUN)), Some(0));
    machine.room().rename("anvil", "forge").unwrap();
    assert_eq!(machine.workspaces(), ["forge"]);
    assert!(stdout(&machine.run(&folder, &["list"], "")).contains("x=pass"));
}

/// A command holds its workspace while it uses the store, so workroom does not rename or delete it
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
        Err(workroom::Error::InUse {
            workspace: workroom::Name::parse("anvil").unwrap(),
            product: "ledgerbook".into()
        })
    );
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    assert!(
        machine.room().delete("anvil").is_ok(),
        "the hold ends with the command"
    );
}

// ---- Principle 0005: command-line rules ----

fn json_of(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text:?}"))
}

#[test]
fn every_data_command_prints_json_with_a_fixed_shape() {
    let store = Store::new("json");
    for (group, value) in [
        ("fast", 1.0),
        ("fast", 2.0),
        ("fast", 3.0),
        ("slow", 10.0),
        ("slow", 12.0),
    ] {
        store.record_ms("cold-load", group, value);
    }

    let recorded = store.run(
        &["--json", "record"],
        r#"{"measurement":"other","observations":[{"name":"ok","kind":"flag","value":true}]}"#,
    );
    assert_eq!(code(&recorded), Some(0));
    assert_eq!(json_of(&stdout(&recorded)), serde_json::json!({ "id": 6 }));

    let listed = json_of(&stdout(
        &store.run(&["list", "--measurement", "other", "--json"], ""),
    ));
    let runs = listed["runs"].as_array().expect("runs is a list");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["measurement"], "other");
    assert_eq!(
        runs[0]["observations"],
        serde_json::json!([{ "name": "ok", "kind": "flag", "value": true }])
    );
    for key in [
        "id",
        "measurement",
        "group",
        "recorded_at_ms",
        "conditions",
        "observations",
    ] {
        assert!(runs[0].get(key).is_some(), "a run has '{key}'");
    }

    let shown = json_of(&stdout(&store.run(&["show", "6", "--json"], "")));
    assert_eq!(shown, runs[0], "show and list give a run the same shape");

    let summary = json_of(&stdout(&store.run(
        &[
            "summary",
            "--measurement",
            "cold-load",
            "--observation",
            "prompt_ms",
            "--json",
        ],
        "",
    )));
    assert_eq!(
        summary,
        serde_json::json!({
            "measurement": "cold-load",
            "required": null,
            "summaries": [{
                "observation": "prompt_ms",
                "groups": [
                    { "group": "fast", "runs": 3, "not_completed": 0, "flags": null, "texts": null, "predicted": null,
                      "number": { "unit": "ms", "better": "lower", "count": 3, "min": 1.0, "median": 2.0, "max": 3.0 } },
                    { "group": "slow", "runs": 2, "not_completed": 0, "flags": null, "texts": null, "predicted": null,
                      "number": { "unit": "ms", "better": "lower", "count": 2, "min": 10.0, "median": 11.0, "max": 12.0 } },
                ],
            }],
        })
    );

    let compared = json_of(&stdout(&store.run(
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
            "--json",
        ],
        "",
    )));
    assert_eq!(compared["difference"], 9.0);
    assert_eq!(compared["within_spread"], false);
    assert_eq!(compared["better"], "fast");
    assert_eq!(compared["signed_difference"], serde_json::Value::Null);
    assert_eq!(compared["a"], summary["summaries"][0]["groups"][0]);
    assert_eq!(compared["b"], summary["summaries"][0]["groups"][1]);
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

#[test]
fn an_error_is_one_line_and_with_json_has_a_stable_code() {
    let store = Store::new("json-errors");
    let plain = store.run(&["record"], "{not json");
    assert_eq!(code(&plain), Some(2));
    let line = stderr(&plain);
    assert_eq!(line.lines().count(), 1, "{line:?}");
    assert!(line.starts_with("ledgerbook: "), "{line:?}");
    assert!(stdout(&plain).is_empty(), "nothing on standard output");

    let as_json = store.run(&["record", "--json"], "{not json");
    assert_eq!(code(&as_json), Some(2));
    assert!(stdout(&as_json).is_empty());
    let error = json_of(&stderr(&as_json));
    assert_eq!(error["error"]["code"], "malformed_run");
    assert!(error["error"]["message"]
        .as_str()
        .unwrap()
        .contains("malformed run"));
}

#[test]
fn usage_errors_follow_the_same_rules() {
    let store = Store::new("usage");
    for args in [&["frobnicate"][..], &["show"], &["list", "--no-such-flag"]] {
        let refused = store.run(args, "");
        assert_eq!(code(&refused), Some(2), "{args:?}");
        let line = stderr(&refused);
        assert_eq!(line.lines().count(), 1, "{args:?}: {line:?}");
        assert!(
            line.starts_with("ledgerbook: ") && line.contains("--help"),
            "{args:?}: {line:?}"
        );
    }
    let as_json = store.run(&["frobnicate", "--json"], "");
    assert_eq!(code(&as_json), Some(2));
    assert_eq!(json_of(&stderr(&as_json))["error"]["code"], "usage");

    let bare = Command::new(env!("CARGO_BIN_EXE_ledgerbook"))
        .env_remove("LEDGERBOOK_DB")
        .output()
        .unwrap();
    assert_eq!(bare.status.code(), Some(2));
    assert!(
        stderr(&bare).contains("a command is needed"),
        "{}",
        stderr(&bare)
    );
}

#[test]
fn help_and_version_go_to_standard_output_with_exit_0() {
    for flag in ["--help", "-h"] {
        let help = Command::new(env!("CARGO_BIN_EXE_ledgerbook"))
            .arg(flag)
            .output()
            .unwrap();
        assert_eq!(help.status.code(), Some(0), "{flag}");
        assert!(stdout(&help).contains("Usage"), "{flag}");
    }
    for flag in ["--version", "-V"] {
        let version = Command::new(env!("CARGO_BIN_EXE_ledgerbook"))
            .arg(flag)
            .output()
            .unwrap();
        assert_eq!(version.status.code(), Some(0), "{flag}");
        assert!(
            stdout(&version).contains(env!("CARGO_PKG_VERSION")),
            "{flag}"
        );
    }
}

#[test]
fn a_closed_output_exits_141() {
    let store = Store::new("closed-output");
    store.record_ms("m", "g", 1.0);
    // Close before spawning so a fast child cannot write before the reader disappears.
    let (reader, writer) = std::io::pipe().expect("create output pipe");
    drop(reader);
    let status = Command::new(env!("CARGO_BIN_EXE_ledgerbook"))
        .arg("--db")
        .arg(&store.path)
        .arg("list")
        .stdout(writer)
        .stderr(Stdio::null())
        .status()
        .expect("run ledgerbook");
    assert_eq!(status.code(), Some(141));
}

/// The platform's shell, to run a one-line command.
#[cfg(unix)]
const SHELL: &str = "sh";
#[cfg(unix)]
const SHELL_FLAG: &str = "-c";
#[cfg(windows)]
const SHELL: &str = "cmd";
#[cfg(windows)]
const SHELL_FLAG: &str = "/C";

/// A script that prints `text` on standard output, kept as long as the value.
///
/// The text is in a file, not an argument: on Windows a quote in an argument reaches `cmd` escaped
/// as `\"`, which `echo` prints as it is.
struct Printing {
    _dir: tempfile::TempDir,
    script: PathBuf,
}

impl Printing {
    fn new(text: &str) -> Self {
        let dir = tempfile::tempdir().expect("make a folder for the script");
        let script = write_script(dir.path(), "print", text, 0);
        Printing { _dir: dir, script }
    }

    /// `before`, then the command line that runs the script with the platform's shell.
    fn after<'a>(&'a self, before: &[&'a str]) -> Vec<&'a str> {
        let mut args = before.to_vec();
        args.extend(script_command(&self.script));
        args
    }
}

/// The command line that runs `script` with the platform's shell.
fn script_command(script: &std::path::Path) -> Vec<&str> {
    let path = script.to_str().expect("a script path in UTF-8");
    #[cfg(unix)]
    return vec!["sh", path];
    #[cfg(windows)]
    return vec!["cmd", "/C", path];
}

/// A shell command that exits with `code`.
#[cfg(unix)]
fn exiting(code: i32) -> String {
    format!("exit {code}")
}

#[cfg(windows)]
fn exiting(code: i32) -> String {
    format!("exit /b {code}")
}

const COLD_LOAD: &str = r#"{"measurement":"cold-load","group":"devstral","observations":[{"name":"prompt_ms","kind":"number","value":8944,"unit":"ms","better":"lower"}]}"#;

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

/// The schema document, as the binary prints it.
fn schema_document() -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_ledgerbook"))
        .arg("schema")
        .output()
        .expect("start ledgerbook");
    assert_eq!(code(&output), Some(0));
    serde_json::from_slice(&output.stdout).expect("the schema is JSON")
}

/// Checks a JSON answer against the named output schema of the document.
fn assert_matches(document: &serde_json::Value, output: &str, answer: &str) {
    let mut schema = document["outputs"][output].clone();
    assert!(!schema.is_null(), "no output schema named '{output}'");
    schema["$defs"] = document["$defs"].clone();
    let validator = jsonschema::validator_for(&schema).expect("a valid output schema");
    let value: serde_json::Value = serde_json::from_str(answer)
        .unwrap_or_else(|e| panic!("{output} is not JSON: {e}: {answer}"));
    let errors: Vec<String> = validator
        .iter_errors(&value)
        .map(|e| e.to_string())
        .collect();
    assert!(
        errors.is_empty(),
        "{output} does not match its schema: {errors:?}\n{answer}"
    );
}

#[test]
fn schema_prints_the_same_document_in_text_and_json_form() {
    let text = Command::new(env!("CARGO_BIN_EXE_ledgerbook"))
        .arg("schema")
        .output()
        .expect("start ledgerbook");
    let json = Command::new(env!("CARGO_BIN_EXE_ledgerbook"))
        .args(["schema", "--json"])
        .output()
        .expect("start ledgerbook");
    let a: serde_json::Value = serde_json::from_slice(&text.stdout).unwrap();
    let b: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(a, b);
}

/// The whole schema document is stored, so any change to an interface shows up in review.
/// Set UPDATE_SNAPSHOTS=1 to write the stored copy after an intended change.
#[test]
fn machine_discovery_describes_visible_flags_and_closed_errors() {
    let contract = schema_document();
    assert_eq!(contract["interface_version"], 2);
    assert_eq!(contract["product_version"], env!("CARGO_PKG_VERSION"));
    assert!(contract["commands"]["rm"]["prompt"].is_string());
    assert!(!contract["commands"].to_string().contains("worker-id"));
    assert!(contract["commands"]["spec run"]["arguments"]
        .to_string()
        .contains("--non-interactive"));
    let store = Store::new("bad-argument");
    let out = store.run(&["--json", "list", "--unexpected"], "");
    assert_matches(&contract, "error", &stderr(&out));
    assert!(json_of(&stderr(&out))["error"]["recovery"].is_string());
}

#[test]
fn the_schema_document_matches_its_snapshot() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/snapshots/schema.json");
    let document = Command::new(env!("CARGO_BIN_EXE_ledgerbook"))
        .arg("schema")
        .output()
        .expect("start ledgerbook");
    let text = String::from_utf8(document.stdout).unwrap();
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(path, &text).expect("write the snapshot");
    }
    let stored =
        std::fs::read_to_string(path).expect("the snapshot exists; run with UPDATE_SNAPSHOTS=1");
    assert_eq!(
        text, stored,
        "the schema changed; review it and update the snapshot"
    );
}

#[test]
fn every_json_output_matches_its_schema() {
    let document = schema_document();
    let store = Store::new("schema-outputs");
    let id = store.record_ms("cold-load", "devstral", 8944.0);
    let recorded = store.run(
        &["--json", "record"],
        &run_text("cold-load", "devstral", 8944.0),
    );
    assert_matches(&document, "record", &stdout(&recorded));
    let printing = Printing::new(&run_text("cold-load", "devstral", 8900.0));
    let ran = store.run(&printing.after(&["--json", "run", "--"]), "");
    assert_eq!(code(&ran), Some(0), "{}", stderr(&ran));
    assert_matches(&document, "run", &stdout(&ran));
    let shown = store.run(&["--json", "show", &id], "");
    assert_matches(&document, "show", &stdout(&shown));
    let listed = store.run(&["--json", "list"], "");
    assert_matches(&document, "list", &stdout(&listed));
    let summary = store.run(
        &[
            "--json",
            "summary",
            "--measurement",
            "cold-load",
            "--observation",
            "prompt_ms",
        ],
        "",
    );
    assert_matches(&document, "summary", &stdout(&summary));
    store.record_ms("cold-load", "other", 9000.0);
    let compared = store.run(
        &[
            "--json",
            "compare",
            "--measurement",
            "cold-load",
            "--observation",
            "prompt_ms",
            "--a",
            "devstral",
            "--b",
            "other",
        ],
        "",
    );
    assert_eq!(code(&compared), Some(0), "{}", stderr(&compared));
    assert_matches(&document, "compare", &stdout(&compared));
    let failed = store.run(&["--json", "show", "999"], "");
    assert_matches(&document, "error", &stderr(&failed));
    let usage = store.run(&["--json", "bogus"], "");
    assert_matches(&document, "error", &stderr(&usage));
}

fn run_text(measurement: &str, group: &str, value: f64) -> String {
    format!(
        r#"{{"measurement":"{measurement}","group":"{group}","observations":[{{"name":"prompt_ms","kind":"number","value":{value},"unit":"ms","better":"lower"}}]}}"#
    )
}

#[test]
fn a_usage_error_is_json_when_json_is_given_anywhere_before_the_command_ends() {
    let store = Store::new("usage-json");
    let after_the_name = store.run(&["bogus", "--json"], "");
    assert_eq!(code(&after_the_name), Some(2));
    assert!(
        stderr(&after_the_name).contains("\"usage\""),
        "{}",
        stderr(&after_the_name)
    );
    let before = store.run(&["--json", "bogus"], "");
    assert!(stderr(&before).contains("\"usage\""), "{}", stderr(&before));
}

#[test]
fn json_after_the_separator_belongs_to_the_measured_command() {
    let store = Store::new("separator");
    let output = store.run(&["run", "--", SHELL, SHELL_FLAG, &exiting(3), "--json"], "");
    assert_eq!(code(&output), Some(1));
    assert!(
        !stderr(&output).contains("{\"error\""),
        "{}",
        stderr(&output)
    );
}

/// A script that prints `body` and ends with `exit_code`, for the platform's shell.
fn write_script(dir: &std::path::Path, name: &str, printed: &str, exit_code: i32) -> PathBuf {
    #[cfg(unix)]
    let (file, text) = (
        dir.join(format!("{name}.sh")),
        format!("#!/bin/sh\nprintf '%s' '{printed}'\nexit {exit_code}\n"),
    );
    #[cfg(windows)]
    let (file, text) = (
        dir.join(format!("{name}.cmd")),
        format!("@echo off\r\necho {printed}\r\nexit /b {exit_code}\r\n"),
    );
    std::fs::write(&file, text).expect("write the script");
    file
}

/// The command line that runs `script` with the platform's shell, as a TOML array.
fn spec_command(script: &std::path::Path) -> String {
    let quoted: Vec<String> = script_command(script)
        .iter()
        .map(|arg| format!("'{arg}'"))
        .collect();
    format!("[{}]", quoted.join(", "))
}

/// A spec file for a script, with a two-value grid and two runs per cell after one warm-up.
fn write_spec(dir: &std::path::Path, name: &str, script: &std::path::Path, extra: &str) -> PathBuf {
    let command = spec_command(script);
    let text = format!(
        "spec = 1\nmeasurement = \"cold-load\"\ncommand = {command}\ntimeout = \"1m\"\nrepeat = 2\nwarmup = 1\n{extra}\n[grid]\nmodel = [\"devstral\", \"qwen\"]\n"
    );
    let file = dir.join(format!("{name}.toml"));
    std::fs::write(&file, text).expect("write the spec");
    file
}

struct SpecDir(tempfile::TempDir);

impl std::ops::Deref for SpecDir {
    type Target = std::path::Path;
    fn deref(&self) -> &Self::Target {
        self.0.path()
    }
}

impl AsRef<std::path::Path> for SpecDir {
    fn as_ref(&self) -> &std::path::Path {
        self.0.path()
    }
}

fn spec_dir(name: &str) -> SpecDir {
    SpecDir(
        tempfile::Builder::new()
            .prefix(&format!("ledgerbook-cli-spec-{name}-"))
            .tempdir()
            .expect("create the spec directory"),
    )
}

fn listed_runs(store: &Store) -> usize {
    if !store.path.exists() {
        return 0;
    }
    let listed = store.run(&["--json", "list"], "");
    let value: serde_json::Value = serde_json::from_str(&stdout(&listed)).expect("list is JSON");
    value["runs"].as_array().map_or(0, Vec::len)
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

/// A background run with `--cell NAME` runs only that cell, as a foreground run does: the job ends
/// with the chosen cell's two recorded runs, and every run recorded is in that cell's group.
#[cfg(unix)]
#[test]
fn a_background_run_with_a_cell_records_only_that_cells_runs() {
    let dir = spec_dir("cell-background");
    let store = Store::in_dir(&dir);
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    let spec = write_spec(&dir, "cell-background", &script, "");
    let started = store.run(
        &[
            "--json",
            "spec",
            "run",
            "--background",
            spec.to_str().unwrap(),
            "--cell",
            "qwen",
        ],
        "",
    );
    assert_eq!(code(&started), Some(0), "{}", stderr(&started));
    let id = json_of(&stdout(&started))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let job = wait_for_job(&store, &id);
    assert_eq!(job["exit"], 0, "{job}");
    assert_eq!(job["completed"], 2, "{job}");
    assert_eq!(job["not_completed"], 0, "{job}");
    let listed = json_of(&stdout(&store.run(&["--json", "list"], "")));
    let groups: Vec<serde_json::Value> = listed["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| run["group"].clone())
        .collect();
    assert_eq!(
        groups,
        [serde_json::json!("qwen"), serde_json::json!("qwen")]
    );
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

impl Store {
    /// Records a run of measurement `m` in `group` with one observation, given as its JSON.
    fn record_observation(&self, group: &str, observation: &str) {
        let run =
            format!(r#"{{"measurement":"m","group":"{group}","observations":[{observation}]}}"#);
        let output = self.run(&["record"], &run);
        assert!(output.status.success(), "{}", stderr(&output));
    }

    fn record_flag(&self, group: &str, value: bool) {
        self.record_observation(
            group,
            &format!(r#"{{"name":"ok","kind":"flag","value":{value}}}"#),
        );
    }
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
            "'ledgerbook-no-such-program-here'",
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
            "command = ['ledgerbook-no-such-program-here', '",
            2,
        );
        let broken = broken.replacen(
            "command = ['ledgerbook-no-such-program-here', '",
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

    /// Starts `ledgerbook` with the arguments and returns it running.
    fn start(store: &Store, args: &[&str]) -> std::process::Child {
        Command::new(env!("CARGO_BIN_EXE_ledgerbook"))
            .arg("--db")
            .arg(&store.path)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start ledgerbook")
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
        panic!("ledgerbook did not end after the interruption");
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

#[cfg(unix)]
mod security {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    const SECRET: &str = "s3cret-token-0123456789";

    fn mode(path: &std::path::Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// Whether the bytes of the file contain the text anywhere.
    fn file_contains(path: &std::path::Path, text: &str) -> bool {
        let bytes = std::fs::read(path).unwrap();
        bytes
            .windows(text.len())
            .any(|window| window == text.as_bytes())
    }

    /// A secret passed as an argument of `run` is not stored, and no output shows it (ADR tgwx).
    #[test]
    fn a_secret_argument_of_run_is_neither_stored_nor_shown() {
        let store = Store::new("secret-argument");
        let script = format!("printf '%s' '{COLD_LOAD}'");
        let ran = store.run(
            &[
                "--json", "run", "--", "sh", "-c", &script, "--token", SECRET,
            ],
            "",
        );
        assert_eq!(code(&ran), Some(0), "{}", stderr(&ran));
        let mut shown = vec![stdout(&ran), stderr(&ran)];
        for args in [
            vec!["show", "1"],
            vec!["--json", "show", "1"],
            vec!["--json", "list"],
            vec!["list"],
        ] {
            let output = store.run(&args, "");
            shown.push(stdout(&output));
            shown.push(stderr(&output));
        }
        for text in &shown {
            assert!(!text.contains(SECRET), "a secret was shown:\n{text}");
        }
        assert!(
            !file_contains(&store.path, SECRET),
            "a secret is in the database file"
        );
        // What is recorded is the program, which says what ran without saying how.
        let record = store.run(&["show", "1"], "");
        assert!(
            stdout(&record).contains("command=sh"),
            "{}",
            stdout(&record)
        );
    }

    /// The same when the command fails: its error does not repeat its arguments.
    #[test]
    fn a_secret_argument_of_a_failing_command_is_not_shown() {
        let store = Store::new("secret-failure");
        let failed = store.run(&["run", "--", "sh", "-c", "exit 3", "--token", SECRET], "");
        assert_eq!(code(&failed), Some(1));
        assert!(!stderr(&failed).contains(SECRET), "{}", stderr(&failed));
        let missing = store.run(
            &["run", "--", "ledgerbook-no-such-program-here", SECRET],
            "",
        );
        assert!(!stderr(&missing).contains(SECRET), "{}", stderr(&missing));
    }

    /// A spec's command is recorded as written; a spec is a shared file that holds no secret.
    #[test]
    fn a_spec_command_is_recorded_as_the_spec_says() {
        let dir = spec_dir("spec-as-written");
        let store = Store::new("spec-as-written");
        let script = write_script(&dir, "ok", COLD_LOAD, 0);
        let spec = write_spec(&dir, "written", &script, "");
        let output = store.run(&["spec", "run", spec.to_str().unwrap()], "");
        assert_eq!(code(&output), Some(0), "{}", stderr(&output));
        let shown = store.run(&["show", "1"], "");
        assert!(
            stdout(&shown).contains(&script.display().to_string()),
            "{}",
            stdout(&shown)
        );
    }

    /// The data directories ledgerbook makes, and the store file in them, are for the owner only.
    #[test]
    fn the_data_directories_and_the_store_are_private_to_the_owner() {
        let dir = tempfile::Builder::new()
            .prefix("ledgerbook-cli-private-")
            .tempdir()
            .unwrap();
        let home = dir.path().to_path_buf();
        let project = home.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let run = |args: &[&str], stdin: &str| {
            let mut child = Command::new(env!("CARGO_BIN_EXE_ledgerbook"))
                .args(args)
                .current_dir(&project)
                .env("HOME", &home)
                .env_remove("LEDGERBOOK_DB")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(stdin.as_bytes())
                .unwrap();
            child.wait_with_output().unwrap()
        };
        let place = workroom_fs::Place {
            home: home.clone(),
            real_home: home.clone(),
            working_dir: project.clone(),
        };
        workroom_fs::workroom(&place)
            .create("anvil", &project, false)
            .expect("create the workspace");
        let recorded = run(&["record"], &run_text("m", "g", 1.0));
        assert_eq!(code(&recorded), Some(0), "{}", stderr(&recorded));
        let root = home.join(".chrysopoet");
        assert_eq!(mode(&root), 0o700, "~/.chrysopoet");
        let workspace = root.join("workspaces/anvil");
        for (path, expected, what) in [
            (
                root.join("workspaces"),
                0o700,
                "the folder of the workspaces",
            ),
            (workspace.clone(), 0o700, "the workspace's folder"),
            (
                workspace.join("workroom"),
                0o700,
                "the record of the workspace",
            ),
            (workspace.join("ledgerbook"), 0o700, "the product's folder"),
            (
                workspace.join("ledgerbook/ledgerbook.db"),
                0o600,
                "the store file",
            ),
        ] {
            assert_eq!(mode(&path), expected, "{what}");
        }
    }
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

/// Records one run with a `memory` observation that was predicted and then measured.
fn record_prediction(store: &Store, group: &str, predicted: f64, measured: f64) {
    let run = format!(
        r#"{{"measurement":"fit","group":"{group}","observations":[{{"name":"memory","kind":"predicted","predicted":{predicted},"measured":{measured},"unit":"GB"}}]}}"#
    );
    let output = store.run(&["record"], &run);
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
}

fn read_predictions(store: &Store, command: &str, extra: &[&str]) -> std::process::Output {
    let mut args = vec![
        "--json",
        command,
        "--measurement",
        "fit",
        "--observation",
        "memory",
    ];
    args.extend_from_slice(extra);
    store.run(&args, "")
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

// ---- the workflow of ADR yufv ----

/// Runs a spec and returns its batch, from the JSON answer.
fn spec_batch(store: &Store, spec: &std::path::Path) -> String {
    let ran = store.run(&["--json", "spec", "run", spec.to_str().unwrap()], "");
    assert_eq!(code(&ran), Some(0), "{}", stderr(&ran));
    assert_matches(&schema_document(), "spec_run", &stdout(&ran));
    json_of(&stdout(&ran))["batch"]
        .as_str()
        .unwrap()
        .to_string()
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

#[test]
fn reviewed_mutations_are_store_bound_and_refuse_changed_last() {
    let store = Store::new("reviewed");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preview.json");
    let file = path.to_str().unwrap();
    let record = |batch: &str| {
        let run = format!(
            r#"{{"measurement":"m","conditions":{{"batch":"{batch}"}},"observations":[{{"name":"x","kind":"flag","value":true}}]}}"#
        );
        assert!(store.run(&["record"], &run).status.success());
    };
    record("old");
    let preview = store.run(
        &["rm", "--json", "--dry-run", "--batch", "last", "1", "1"],
        "",
    );
    assert_eq!(code(&preview), Some(0), "{}", stderr(&preview));
    assert_matches(&schema_document(), "mutation_preview", &stdout(&preview));
    assert_eq!(json_of(&stdout(&preview))["count"], 1);
    std::fs::write(&path, preview.stdout).unwrap();
    record("new");
    let refused = store.run(
        &[
            "--non-interactive",
            "rm",
            "--yes",
            "--batch",
            "last",
            "1",
            "--expect",
            file,
        ],
        "",
    );
    assert_eq!(code(&refused), Some(2));
    assert_eq!(
        code(&store.run(&["--non-interactive", "rm", "1"], "")),
        Some(2)
    );
    assert_eq!(listed_runs(&store), 2);
    assert_eq!(
        code(&store.run(&["rm", "--yes", "--measurement", "x", "1"], "")),
        Some(2)
    );
    assert_eq!(
        code(&store.run(&["tag", "--tag", "keep", "1", "999"], "")),
        Some(2)
    );
    for operation in ["tag", "untag", "rm"] {
        let mut args = if operation == "rm" {
            vec!["rm", "--yes"]
        } else {
            vec!["tag", "--tag", "keep"]
        };
        if operation == "untag" {
            args.push("--remove");
        }
        args.extend(["--json", "--batch", "old", "1", "--dry-run"]);
        let preview = store.run(&args, "");
        assert_matches(&schema_document(), "mutation_preview", &stdout(&preview));
        assert_eq!(json_of(&stdout(&preview))["operation"], operation);
        std::fs::write(&path, preview.stdout).unwrap();
        args.pop();
        args.extend(["--expect", file]);
        let result = store.run(&args, "");
        assert_eq!(code(&result), Some(0), "{}", stderr(&result));
    }
    assert_eq!(listed_runs(&store), 1);
}

#[test]
fn runs_are_tagged_left_out_and_removed_with_confirmation() {
    let store = Store::new("tags");
    for value in [1.0, 2.0, 3.0] {
        store.record_ms("m", "g", value);
    }
    let tagged = store.run(&["--json", "tag", "--tag", "excluded", "1", "2"], "");
    assert_eq!(code(&tagged), Some(0), "{}", stderr(&tagged));
    assert_matches(&schema_document(), "tag", &stdout(&tagged));
    assert_eq!(json_of(&stdout(&tagged))["changed"], 2);
    let shown = store.run(&["--json", "show", "1"], "");
    assert_matches(&schema_document(), "show", &stdout(&shown));
    assert_eq!(
        json_of(&stdout(&shown))["tags"],
        serde_json::json!(["excluded"])
    );
    let without = store.run(&["--json", "list", "--without-tag", "excluded"], "");
    assert_eq!(
        json_of(&stdout(&without))["runs"].as_array().unwrap().len(),
        1
    );
    let summary = store.run(
        &[
            "--json",
            "summary",
            "--measurement",
            "m",
            "--observation",
            "prompt_ms",
            "--without-tag",
            "excluded",
        ],
        "",
    );
    assert_eq!(
        json_of(&stdout(&summary))["summaries"][0]["groups"][0]["number"]["count"],
        1
    );
    let untagged = store.run(&["tag", "--tag", "excluded", "--remove", "2"], "");
    assert_eq!(code(&untagged), Some(0));

    // Without a terminal and without --yes, nothing is removed.
    let refused = store.run(&["--json", "rm", "1", "2"], "");
    assert_eq!(code(&refused), Some(2));
    assert!(
        stderr(&refused).contains("\"not_confirmed\""),
        "{}",
        stderr(&refused)
    );
    assert_eq!(listed_runs(&store), 3);
    let removed = store.run(&["--json", "rm", "--yes", "1", "2"], "");
    assert_eq!(code(&removed), Some(0), "{}", stderr(&removed));
    assert_matches(&schema_document(), "rm", &stdout(&removed));
    assert_eq!(listed_runs(&store), 1);
    let unknown = store.run(&["--json", "rm", "--yes", "99"], "");
    assert_eq!(code(&unknown), Some(2));
    let nothing = store.run(&["--json", "rm", "--yes"], "");
    assert_eq!(code(&nothing), Some(2));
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

/// Follows the background job `id` with `status` until it has ended, and returns it. Fails after
/// 60 seconds, polling every 100 milliseconds.
#[cfg(unix)]
fn wait_for_job(store: &Store, id: &str) -> serde_json::Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let status = store.run(&["--json", "status", id], "");
        assert_eq!(code(&status), Some(0), "{}", stderr(&status));
        let job = json_of(&stdout(&status));
        if job["state"] == "finished" {
            assert_matches(&schema_document(), "status_job", &stdout(&status));
            return job;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the job did not end: {job}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// `status` lists the ten newest jobs, the newest first, and `--all` every one; a job that wrote
/// no batch has no counts, and its text says so.
#[test]
fn status_lists_the_jobs_newest_first_at_most_ten_unless_all() {
    let dir = tempfile::Builder::new()
        .prefix("ledgerbook-status-")
        .tempdir()
        .unwrap();
    let folder = dir.path();
    let jobs = folder.join("ledgerbook.db.jobs");
    std::fs::create_dir_all(&jobs).unwrap();
    let store = Store::at(folder.join("ledgerbook.db"));
    let ids: Vec<String> = (1..=12)
        .map(|day| format!("202612{day:02}T120000-aaaa-{day}"))
        .collect();
    ledgerbook_sqlite::SqliteStore::open(&store.path).unwrap();
    for id in &ids {
        std::fs::write(
            jobs.join(format!("{id}.json")),
            serde_json::json!({"spec": "/s.toml", "started_ms": 1}).to_string(),
        )
        .unwrap();
        std::fs::write(jobs.join(format!("{id}.done")), "0").unwrap();
    }
    let listed = |args: &[&str]| -> Vec<serde_json::Value> {
        let output = store.run(args, "");
        assert_eq!(code(&output), Some(0), "{}", stderr(&output));
        assert_matches(&schema_document(), "status", &stdout(&output));
        json_of(&stdout(&output))["jobs"]
            .as_array()
            .unwrap()
            .clone()
    };
    let newest = listed(&["--json", "status"]);
    assert_eq!(newest.len(), 10);
    assert_eq!(newest[0]["id"], ids[11].as_str());
    assert_eq!(newest[9]["id"], ids[2].as_str());
    assert_eq!(newest[0]["batch"], serde_json::Value::Null);
    assert_eq!(newest[0]["completed"], serde_json::Value::Null);
    assert_eq!(listed(&["--json", "status", "--all"]).len(), 12);
    let text = stdout(&store.run(&["status"], ""));
    assert!(text.contains("runs not counted"), "{text}");
}

#[cfg(unix)]
#[test]
fn workflow_guide_selects_both_groups_and_pins_the_job_batch() {
    let dir = spec_dir("workflow-guide");
    let store = Store::in_dir(&dir);
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../measurements/review/spec.toml"
    );
    let checked = store.run(
        &[
            "--json", "spec", "check", path, "--cell", "fast", "--cell", "slow",
        ],
        "",
    );
    assert_eq!(code(&checked), Some(0), "{}", stderr(&checked));
    assert_eq!(
        json_of(&stdout(&checked))["execution"]["recorded_executions"],
        14
    );
    let started = store.run(
        &[
            "--json",
            "spec",
            "run",
            path,
            "--cell",
            "fast",
            "--cell",
            "slow",
            "--background",
        ],
        "",
    );
    let job = wait_for_job(&store, json_of(&stdout(&started))["id"].as_str().unwrap());
    let batch = job["batch"].as_str().unwrap();
    let result = store.run(
        &[
            "summary",
            "--measurement",
            "review-demo",
            "--batch",
            batch,
            "--require-coverage",
            "wall_time",
            "--expect-group",
            "fast",
            "--expect-group",
            "slow",
        ],
        "",
    );
    assert_eq!(code(&result), Some(0), "{}", stderr(&result));
    let out = store.run(
        &[
            "--json",
            "compare",
            "--measurement",
            "review-demo",
            "--batch",
            batch,
            "--observation",
            "wall_time",
            "--a",
            "fast",
            "--b",
            "slow",
            "--pair-by",
            "case",
            "--pair-coverage",
            "--selection",
            "--require-better",
            "slow",
        ],
        "",
    );
    assert!(matches!(code(&out), Some(0 | 3)), "{}", stderr(&out));
    assert_matches(&schema_document(), "compare_paired_coverage", &stdout(&out));
    assert_eq!(json_of(&stdout(&out))["pairs"], 7);
}

#[cfg(unix)]
#[test]
fn workspace_worker_holds_until_death_and_status_recovers() {
    let machine = Machine::new("worker-lock");
    let project = machine.folder("project");
    machine.init(&project, "project");
    let file = project.join("job.toml");
    std::fs::write(&file,r#"spec=1
measurement="worker"
command=["sh","-c","if test -e first; then touch waiting; while test ! -e release; do sleep 0.05; done; else touch first; fi"]
repeat=2
timeout="10s"
output="none"
"#).unwrap();
    let launch = machine.run(
        &project,
        &["--json", "spec", "run", "job.toml", "--background"],
        "",
    );
    assert_eq!(code(&launch), Some(0), "{}", stderr(&launch));
    let job = json_of(&stdout(&launch));
    let id = job["id"].as_str().unwrap();
    let start = std::time::Instant::now();
    while !project.join("waiting").exists() {
        assert!(start.elapsed() < std::time::Duration::from_secs(8), "{job}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let status = || {
        json_of(&stdout(&machine.run(
            &project,
            &["status", id, "--json"],
            "",
        )))
    };
    assert_eq!(status()["state"], "active");
    assert!(matches!(
        machine.room().rename("project", "other"),
        Err(workroom::Error::InUse { .. })
    ));
    assert!(matches!(
        machine.room().delete("project"),
        Err(workroom::Error::InUse { .. })
    ));
    let ready = PathBuf::from(job["log"].as_str().unwrap()).with_extension("ready");
    let pid = std::fs::read_to_string(ready)
        .unwrap()
        .parse::<u32>()
        .unwrap();
    assert!(Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .unwrap()
        .success());
    std::fs::write(project.join("release"), "").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while status()["state"] == "active" {
        assert!(std::time::Instant::now() < deadline);
    }
    let stopped = status();
    assert_eq!(stopped["state"], "interrupted");
    assert_eq!(stopped["completed"], 1);
    machine.room().rename("project", "other").unwrap();
    machine.room().delete("other").unwrap();
}

#[cfg(unix)]
#[test]
fn a_background_run_is_followed_with_status_until_it_ends() {
    let dir = spec_dir("background");
    let store = Store::in_dir(&dir);
    let script = write_script(&dir, "ok", COLD_LOAD, 0);
    let spec = write_spec(&dir, "background", &script, "");
    let started = store.run(
        &[
            "--json",
            "spec",
            "run",
            "--background",
            spec.to_str().unwrap(),
        ],
        "",
    );
    assert_eq!(code(&started), Some(0), "{}", stderr(&started));
    assert_matches(&schema_document(), "spec_run_background", &stdout(&started));
    let id = json_of(&stdout(&started))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let job = wait_for_job(&store, &id);
    assert_eq!(job["exit"], 0, "{job}");
    assert_eq!(job["completed"], 4, "{job}");
    let second = Store::at(dir.join("second.db"));
    second.record_ms("m", "x", 1.0);
    assert_eq!(code(&second.run(&["status", &id], "")), Some(2));
    assert_eq!(
        json_of(&stdout(&second.run(&["status", "--json"], "")))["jobs"],
        serde_json::json!([])
    );
    assert_eq!(job["not_completed"], 0, "{job}");
    assert_eq!(listed_runs(&store), 4);
    // The counts are the runs of the job's batch in the store.
    let batch = job["batch"].as_str().expect("the job names its batch");
    let of_batch = store.run(&["--json", "list", "--batch", batch], "");
    assert_eq!(
        json_of(&stdout(&of_batch))["runs"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    let all = store.run(&["--json", "status"], "");
    assert_matches(&schema_document(), "status", &stdout(&all));
    let every = store.run(&["--json", "status", "--all"], "");
    assert_eq!(code(&every), Some(0), "{}", stderr(&every));
    assert_matches(&schema_document(), "status", &stdout(&every));
    let both = store.run(&["status", "--all", &id], "");
    assert_eq!(code(&both), Some(2), "--all names no job");
    let unknown = store.run(&["--json", "status", "no-such-job"], "");
    assert_eq!(code(&unknown), Some(2));

    // Final output is flushed to the job log before `.done` is published.
    let log_text = std::fs::read_to_string(job["log"].as_str().unwrap()).unwrap();
    assert!(
        log_text.contains("recorded 4 runs:"),
        "expected flushed final summary in job log once finished: {log_text}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let log_mode = std::fs::metadata(job["log"].as_str().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(log_mode, 0o600, "job log should be mode 0o600");
    }
}

#[cfg(unix)]
#[test]
fn background_run_accepts_cell_name_starting_with_dash() {
    let dir = spec_dir("bg-dash-cell");
    let store = Store::in_dir(&dir);
    let spec = dir.0.path().join("spec.toml");
    std::fs::write(
        &spec,
        r#"spec = 1
measurement = "dash-cells"
command = ["sh", "-c", "true"]
output = "none"
repeat = 1
timeout = "10s"

[[cell]]
name = "-fast"

[[cell]]
name = "slow"
"#,
    )
    .unwrap();
    let started = store.run(
        &[
            "--json",
            "spec",
            "run",
            "--background",
            "--cell=-fast",
            spec.to_str().unwrap(),
        ],
        "",
    );
    assert_eq!(code(&started), Some(0), "{}", stderr(&started));
    let id = json_of(&stdout(&started))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let job = wait_for_job(&store, &id);
    assert_eq!(job["exit"], 0, "{job}");
    assert_eq!(job["completed"], 1, "{job}");
    let listed = store.run(&["--json", "list", "--measurement", "dash-cells"], "");
    let runs = json_of(&stdout(&listed))["runs"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["group"], "-fast");
}

// ---- ADR yufv: what a store holds, wrong names, and plain text ----

/// A store with two measurements: `m` with runs that passed and failed in groups `a` and `b`, and
/// `other` with one run.
fn store_of_two_measurements(name: &str) -> Store {
    let store = Store::new(name);
    store.record_with_completed("a", 1.0, true);
    store.record_with_completed("a", 2.0, true);
    store.record_with_completed("b", 9.0, false);
    store.record_ms("other", "x", 5.0);
    store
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
fn a_usage_error_names_what_is_missing() {
    let store = Store::new("usage-missing");
    let refused = store.run(&["summary", "--observation", "x"], "");
    assert_eq!(code(&refused), Some(2));
    let line = stderr(&refused);
    assert_eq!(line.lines().count(), 1, "{line:?}");
    assert!(line.contains("--measurement <MEASUREMENT>"), "{line:?}");
    let as_json = json_of(&stderr(
        &store.run(&["--json", "compare", "--measurement", "m"], ""),
    ));
    assert_eq!(as_json["error"]["code"], "usage");
    let message = as_json["error"]["message"].as_str().unwrap();
    assert!(message.contains("--observation <OBSERVATION>"), "{message}");
}

#[test]
fn the_commands_that_read_one_measurement_show_it_as_required() {
    for command in ["summary", "compare", "report"] {
        let help = Command::new(env!("CARGO_BIN_EXE_ledgerbook"))
            .args([command, "--help"])
            .output()
            .unwrap();
        let usage = stdout(&help)
            .lines()
            .find(|line| line.starts_with("Usage:"))
            .unwrap()
            .to_string();
        assert!(usage.contains(" --measurement <MEASUREMENT>"), "{usage}");
        assert!(!usage.contains("[--measurement"), "{usage}");
    }
}

#[test]
fn help_text_names_no_adr() {
    fn check(path: &[&str]) {
        let help = Command::new(env!("CARGO_BIN_EXE_ledgerbook"))
            .args(path)
            .arg("--help")
            .output()
            .unwrap();
        let text = stdout(&help);
        assert!(!text.contains("ADR"), "{path:?}: {text}");
    }
    check(&[]);
    for path in [
        &["record"][..],
        &["run"],
        &["spec"],
        &["spec", "check"],
        &["spec", "run"],
        &["measurement"],
        &["measurement", "list"],
        &["list"],
        &["show"],
        &["summary"],
        &["report"],
        &["tag"],
        &["rm"],
        &["status"],
        &["compare"],
        &["schema"],
    ] {
        check(path);
    }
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

/// Records one run of the measurement `probe` in `group`, with the text observation `outcome`.
fn record_outcome(store: &Store, group: &str, outcome: &str) {
    let run = format!(
        r#"{{"measurement":"probe","group":"{group}","observations":[{{"name":"outcome","kind":"text","value":"{outcome}"}}]}}"#
    );
    let output = store.run(&["record"], &run);
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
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

// ---------------------------------------------------------------------------------------------
// `compare --require-better`: the verdict as an exit code (ADR j3at)

/// `fast` (1 to 3 ms) and `slow` (10 to 12 ms) apart, and `near` (2.5 to 4.5 ms) overlapping `fast`.
fn store_for_required(name: &str) -> Store {
    let store = Store::new(name);
    for value in [1.0, 2.0, 3.0] {
        store.record_ms("cold-load", "fast", value);
    }
    for value in [10.0, 11.0, 12.0] {
        store.record_ms("cold-load", "slow", value);
    }
    for value in [2.5, 3.5, 4.5] {
        store.record_ms("cold-load", "near", value);
    }
    store
}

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
fn migrate_previews_and_upgrades_v2_store_with_0o600_backup_and_recovery_hint() {
    let store = Store::new("migrate-v2");
    {
        let conn = rusqlite::Connection::open(&store.path).expect("create v2 db");
        conn.execute_batch(
            "CREATE TABLE runs (
                id             INTEGER PRIMARY KEY AUTOINCREMENT,
                measurement    TEXT NOT NULL,
                grp            TEXT NOT NULL,
                recorded_at_ms INTEGER NOT NULL,
                conditions     TEXT NOT NULL,
                observations   TEXT NOT NULL,
                raw            TEXT
            );
            CREATE TABLE tags (
                run_id  INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
                tag     TEXT NOT NULL,
                PRIMARY KEY (run_id, tag)
            );
            CREATE TABLE reserved_batches (
                id TEXT PRIMARY KEY
            );
            INSERT INTO runs (id, measurement, grp, recorded_at_ms, conditions, observations, raw) VALUES
              (7, 'm', 'g', 1700000000000, '{\"batch\":\"b1\",\"env\":\"prod\"}',
               '[{\"name\":\"ms\",\"kind\":\"number\",\"value\":12.5,\"unit\":\"ms\",\"better\":\"lower\"}]',
               'raw-payload-7');
            INSERT INTO tags (run_id, tag) VALUES (7, 'keep');
            PRAGMA user_version = 2;",
        )
        .expect("seed v2 db");
    }

    // Read-only commands refuse a v2 store with an actionable recovery hint.
    let blocked = store.run(&["--json", "list", "--measurement", "m"], "");
    assert_eq!(code(&blocked), Some(1), "{}", stdout(&blocked));
    let err = json_of(&stderr(&blocked));
    assert_eq!(err["error"]["code"], "store_schema_unsupported");
    assert!(
        err["error"]["recovery"]
            .as_str()
            .unwrap()
            .contains("ledgerbook migrate"),
        "{err}"
    );

    // Dry-run previews the migration without modifying user_version or creating a backup.
    let preview = store.run(&["--json", "migrate", "--dry-run"], "");
    assert_eq!(code(&preview), Some(0), "{}", stderr(&preview));
    assert_matches(&schema_document(), "migrate", &stdout(&preview));
    let preview_doc = json_of(&stdout(&preview));
    assert_eq!(preview_doc["dry_run"], true);
    assert_eq!(preview_doc["from_version"], 2);
    assert_eq!(preview_doc["to_version"], 3);
    assert_eq!(preview_doc["needs_migration"], true);
    assert_eq!(preview_doc["runs"], 1);
    assert_eq!(preview_doc["tags"], 1);
    assert_eq!(preview_doc["raw_rows"], 1);
    let backup_path = PathBuf::from(preview_doc["backup"].as_str().unwrap());
    assert!(!backup_path.exists(), "dry-run must not write backup");

    // Apply migration.
    let migrated = store.run(&["--json", "migrate"], "");
    assert_eq!(code(&migrated), Some(0), "{}", stderr(&migrated));
    assert_matches(&schema_document(), "migrate", &stdout(&migrated));
    let report = json_of(&stdout(&migrated));
    assert_eq!(report["dry_run"], false);
    assert_eq!(report["migrated"], true);
    assert_eq!(report["from_version"], 2);
    assert_eq!(report["to_version"], 3);
    assert_eq!(report["runs"], 1);
    assert_eq!(report["tags"], 1);
    assert_eq!(report["raw_rows"], 1);
    assert_eq!(report["batches"], 1);
    assert!(backup_path.exists(), "backup snapshot must exist");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&backup_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Re-running migrate is a clean no-op.
    let noop = store.run(&["--json", "migrate"], "");
    assert_eq!(code(&noop), Some(0), "{}", stderr(&noop));
    assert_matches(&schema_document(), "migrate", &stdout(&noop));
    let noop_doc = json_of(&stdout(&noop));
    assert_eq!(noop_doc["migrated"], false);
    assert_eq!(noop_doc["from_version"], 3);

    // Migrated store serves reads, condition pushdown, tags, and raw payload intact.
    let shown = store.run(&["--json", "show", "7"], "");
    assert_eq!(code(&shown), Some(0), "{}", stderr(&shown));
    let shown_doc = json_of(&stdout(&shown));
    assert_eq!(shown_doc["id"], 7);
    assert_eq!(shown_doc["tags"], serde_json::json!(["keep"]));
    assert_eq!(shown_doc["conditions"]["env"], "prod");

    let conn = rusqlite::Connection::open(&store.path).expect("reopen migrated db");
    let raw: String = conn
        .query_row("SELECT raw FROM run_raw WHERE run_id = 7", [], |r| r.get(0))
        .expect("migrated run_raw row");
    assert_eq!(raw, "raw-payload-7");
}

#[test]
fn schema_documents_required_fields_constraints_and_closed_enums() {
    let schema = schema_document();
    let input_run = &schema["input"]["run"];
    assert_eq!(input_run["properties"]["measurement"]["maxLength"], 128);
    assert_eq!(
        input_run["properties"]["group"]["anyOf"][1]["maxLength"],
        128
    );
    assert_eq!(input_run["properties"]["observations"]["minItems"], 1);
    assert_eq!(
        input_run["$defs"]["observation"]["oneOf"][0]["properties"]["name"]["maxLength"],
        128
    );

    let defs = &schema["$defs"];
    assert!(defs["error"]["properties"]["error"]["required"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("recovery")));
    assert!(defs["job"]["required"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("recovery")));
    assert!(defs["run"]["required"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("tags")));
    assert!(defs["spec_checked"]["required"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("execution")));
    assert!(defs["spec_run"]["required"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("progress_tail")));

    let decisions = &defs["selection"]["properties"]["decisions"]["items"]["properties"];
    assert!(decisions["method"]["enum"].is_array());
    assert!(decisions["reason"]["enum"].is_array());
    assert!(decisions["acceptance"]["anyOf"][1]["enum"].is_array());

    // Dead "dir" argument is not documented on any command.
    let commands = schema["commands"].as_object().unwrap();
    for (name, cmd) in commands {
        if let Some(args) = cmd.get("args").and_then(|v| v.as_array()) {
            assert!(
                !args.iter().any(|a| a.as_str() == Some("dir")),
                "command '{name}' still advertises dead arg 'dir'"
            );
        }
    }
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

    // `ledgerbook run` distinguishes empty stdout from non-JSON stdout.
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

#[test]
fn status_truncation_rm_tag_missing_db_and_cross_workspace_batch_hints() {
    let schema = schema_document();

    // 1. Missing --db on rm/tag returns store_unreachable (not io).
    let dir = tempfile::Builder::new()
        .prefix("ledgerbook-missing-mut-")
        .tempdir()
        .unwrap();
    let missing = dir.path().join("does-not-exist.db");
    for args in [
        &["--json", "rm", "1", "--yes"][..],
        &["--json", "tag", "--tag", "foo", "1"],
    ] {
        let res = Store::at(missing.clone()).run(args, "");
        assert_eq!(code(&res), Some(1), "{args:?}: {}", stderr(&res));
        assert_eq!(
            json_of(&stderr(&res))["error"]["code"],
            "store_unreachable",
            "{args:?}: {}",
            stderr(&res)
        );
    }

    // 2. status truncation flag in JSON and stderr notice in text mode.
    let status_store = Store::in_dir(dir.path());
    assert_eq!(code(&status_store.run(&["record"], FLAG_RUN)), Some(0));
    let jobs_dir = dir.path().join("store.db.jobs");
    std::fs::create_dir_all(&jobs_dir).unwrap();
    for i in 0..22 {
        let id = format!("20261230T1000{:02}-{i:04x}", i);
        let record = serde_json::json!({
            "spec": "spec.toml",
            "started_ms": 1_767_000_000_000_i64 + i as i64 * 1000,
        });
        std::fs::write(
            jobs_dir.join(format!("{id}.json")),
            serde_json::to_string(&record).unwrap(),
        )
        .unwrap();
        std::fs::write(jobs_dir.join(format!("{id}.done")), "0").unwrap();
    }

    let status_text = status_store.run(&["status"], "");
    assert_eq!(code(&status_text), Some(0), "{}", stderr(&status_text));
    assert!(
        stderr(&status_text).contains("showing the newest 10 of 22 jobs"),
        "{}",
        stderr(&status_text)
    );

    let status_json = status_store.run(&["--json", "status"], "");
    assert_eq!(code(&status_json), Some(0), "{}", stderr(&status_json));
    assert_matches(&schema, "status", &stdout(&status_json));
    let status_doc = json_of(&stdout(&status_json));
    assert_eq!(status_doc["truncated"], true);
    assert_eq!(status_doc["jobs"].as_array().unwrap().len(), 10);

    let status_all = status_store.run(&["--json", "status", "--all"], "");
    assert_eq!(code(&status_all), Some(0), "{}", stderr(&status_all));
    assert_matches(&schema, "status", &stdout(&status_all));
    let status_all_doc = json_of(&stdout(&status_all));
    assert_eq!(status_all_doc["truncated"], false);
    assert_eq!(status_all_doc["jobs"].as_array().unwrap().len(), 22);

    // 3. Cross-workspace batch hints on rm --batch and tag --batch.
    let machine = Machine::new("mut-cross-ws");
    let ws_a = machine.folder("ws-a");
    let ws_b = machine.folder("ws-b");
    machine.init(&ws_a, "alpha");
    machine.init(&ws_b, "beta");
    let batch_id = "20261230T111111-beef";
    let run_a = format!(
        r#"{{"measurement":"m","conditions":{{"batch":"{batch_id}"}},"observations":[{{"name":"x","kind":"flag","value":true}}]}}"#
    );
    assert_eq!(code(&machine.run(&ws_a, &["record"], &run_a)), Some(0));
    assert_eq!(code(&machine.run(&ws_b, &["record"], FLAG_RUN)), Some(0));

    for args in [
        &["--json", "rm", "--batch", batch_id, "--yes"][..],
        &["--json", "tag", "--tag", "keep", "--batch", batch_id],
    ] {
        let res = machine.run(&ws_b, args, "");
        assert_eq!(code(&res), Some(2), "{args:?}: {}", stderr(&res));
        let err_doc = json_of(&stderr(&res));
        assert_eq!(err_doc["error"]["code"], "no_batch", "{err_doc}");
        assert_eq!(err_doc["error"]["batch"], batch_id, "{err_doc}");
        let workspaces = err_doc["error"]["workspaces"].as_array().unwrap();
        assert_eq!(workspaces.len(), 1, "{err_doc}");
        assert_eq!(workspaces[0]["name"], "alpha", "{err_doc}");
    }
}
