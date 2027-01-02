#![allow(dead_code)]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

pub struct Store {
    pub path: PathBuf,
    _dir: Option<tempfile::TempDir>,
}

impl Store {
    pub fn new(name: &str) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(&format!("poet-eval-cli-{name}-"))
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
    pub fn in_dir(dir: &std::path::Path) -> Self {
        Store {
            path: dir.join("store.db"),
            _dir: None,
        }
    }

    pub fn at(path: PathBuf) -> Self {
        Store { path, _dir: None }
    }

    pub fn run(&self, args: &[&str], stdin: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
            .arg("--db")
            .arg(&self.path)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start poet-eval");
        if let Some(mut input) = child.stdin.take() {
            input.write_all(stdin.as_bytes()).expect("write stdin");
        }
        child.wait_with_output().expect("wait for poet-eval")
    }

    /// Records one run with a `prompt_ms` observation and returns its id.
    pub fn record_ms(&self, measurement: &str, group: &str, value: f64) -> String {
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

    /// Records one run of `measurement` with a `prompt_ms` observation and `passed`.
    pub fn record_with_completed(&self, group: &str, value: f64, passed: bool) {
        let run = format!(
            r#"{{"measurement":"m","group":"{group}","observations":[{{"name":"prompt_ms","kind":"number","value":{value},"unit":"ms","better":"lower"}},{{"name":"completed","kind":"flag","value":{passed}}}]}}"#
        );
        let output = self.run(&["record"], &run);
        assert!(output.status.success(), "{}", stderr(&output));
    }

    pub fn summary_of(&self, observation: &str, extra: &[&str]) -> Output {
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

    /// Records a run of measurement `m` in `group` with one observation, given as its JSON.
    pub fn record_observation(&self, group: &str, observation: &str) {
        let run =
            format!(r#"{{"measurement":"m","group":"{group}","observations":[{observation}]}}"#);
        let output = self.run(&["record"], &run);
        assert!(output.status.success(), "{}", stderr(&output));
    }

    pub fn record_flag(&self, group: &str, value: bool) {
        self.record_observation(
            group,
            &format!(r#"{{"name":"ok","kind":"flag","value":{value}}}"#),
        );
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        if self._dir.is_none() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

pub fn code(output: &Output) -> Option<i32> {
    output.status.code()
}

pub fn json_of(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text:?}"))
}

/// A user's machine for the workspace tests: a home directory, and folders to work in.
pub struct Machine {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub home: PathBuf,
}

impl Machine {
    pub fn new(name: &str) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(&format!("poet-eval-{name}-"))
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
    pub fn folder(&self, path: &str) -> PathBuf {
        let dir = self.root.join(path);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Runs poet-eval with no `--db`, from `folder`, with this machine's home directory.
    pub fn run(&self, folder: &std::path::Path, args: &[&str], stdin: &str) -> Output {
        let mut child = self.command(folder, args).spawn().expect("start poet-eval");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(stdin.as_bytes())
            .expect("write stdin");
        child.wait_with_output().expect("wait for poet-eval")
    }

    pub fn command(&self, folder: &std::path::Path, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_poet-eval"));
        command
            .args(args)
            .current_dir(folder)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env_remove("POET_EVAL_DB")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// The workspaces of this machine, as poet-workspace keeps them.
    pub fn room(
        &self,
    ) -> poet_workspace::Workspaces<poet_workspace_fs::FsRegistry, poet_workspace_fs::FsDirectories>
    {
        poet_workspace_fs::workspaces(&poet_workspace_fs::Place {
            home: self.home.clone(),
            real_home: self.home.clone(),
            working_dir: self.root.clone(),
        })
    }

    /// Creates the workspace `name` for `folder`, as `poet-workspace init` does.
    pub fn init(&self, folder: &std::path::Path, name: &str) {
        self.room()
            .create(name, folder, false)
            .expect("create the workspace");
    }

    /// The names of the workspace folders.
    pub fn workspaces(&self) -> Vec<String> {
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

pub const FLAG_RUN: &str =
    r#"{"measurement":"m","group":"g","observations":[{"name":"x","kind":"flag","value":true}]}"#;

/// The platform's shell, to run a one-line command.
#[cfg(unix)]
pub const SHELL: &str = "sh";
#[cfg(unix)]
pub const SHELL_FLAG: &str = "-c";
#[cfg(windows)]
pub const SHELL: &str = "cmd";
#[cfg(windows)]
pub const SHELL_FLAG: &str = "/C";

/// A script that prints `text` on standard output, kept as long as the value.
///
/// The text is in a file, not an argument: on Windows a quote in an argument reaches `cmd` escaped
/// as `\"`, which `echo` prints as it is.
pub struct Printing {
    _dir: tempfile::TempDir,
    script: PathBuf,
}

impl Printing {
    pub fn new(text: &str) -> Self {
        let dir = tempfile::tempdir().expect("make a folder for the script");
        let script = write_script(dir.path(), "print", text, 0);
        Printing { _dir: dir, script }
    }

    /// `before`, then the command line that runs the script with the platform's shell.
    pub fn after<'a>(&'a self, before: &[&'a str]) -> Vec<&'a str> {
        let mut args = before.to_vec();
        args.extend(script_command(&self.script));
        args
    }
}

/// The command line that runs `script` with the platform's shell.
pub fn script_command(script: &std::path::Path) -> Vec<&str> {
    let path = script.to_str().expect("a script path in UTF-8");
    #[cfg(unix)]
    return vec!["sh", path];
    #[cfg(windows)]
    return vec!["cmd", "/C", path];
}

/// A shell command that exits with `code`.
#[cfg(unix)]
pub fn exiting(code: i32) -> String {
    format!("exit {code}")
}

#[cfg(windows)]
pub fn exiting(code: i32) -> String {
    format!("exit /b {code}")
}

pub const COLD_LOAD: &str = r#"{"measurement":"cold-load","group":"devstral","observations":[{"name":"prompt_ms","kind":"number","value":8944,"unit":"ms","better":"lower"}]}"#;

/// The schema document, as the binary prints it.
pub fn schema_document() -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
        .arg("schema")
        .output()
        .expect("start poet-eval");
    assert_eq!(code(&output), Some(0));
    serde_json::from_slice(&output.stdout).expect("the schema is JSON")
}

/// Checks a JSON answer against the named output schema of the document.
pub fn assert_matches(document: &serde_json::Value, output: &str, answer: &str) {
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

pub fn run_text(measurement: &str, group: &str, value: f64) -> String {
    format!(
        r#"{{"measurement":"{measurement}","group":"{group}","observations":[{{"name":"prompt_ms","kind":"number","value":{value},"unit":"ms","better":"lower"}}]}}"#
    )
}

/// A script that prints `body` and ends with `exit_code`, for the platform's shell.
pub fn write_script(dir: &std::path::Path, name: &str, printed: &str, exit_code: i32) -> PathBuf {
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
pub fn spec_command(script: &std::path::Path) -> String {
    let quoted: Vec<String> = script_command(script)
        .iter()
        .map(|arg| format!("'{arg}'"))
        .collect();
    format!("[{}]", quoted.join(", "))
}

/// A spec file for a script, with a two-value grid and two runs per cell after one warm-up.
pub fn write_spec(
    dir: &std::path::Path,
    name: &str,
    script: &std::path::Path,
    extra: &str,
) -> PathBuf {
    let command = spec_command(script);
    let text = format!(
        "spec = 1\nmeasurement = \"cold-load\"\ncommand = {command}\ntimeout = \"1m\"\nrepeat = 2\nwarmup = 1\n{extra}\n[grid]\nmodel = [\"devstral\", \"qwen\"]\n"
    );
    let file = dir.join(format!("{name}.toml"));
    std::fs::write(&file, text).expect("write the spec");
    file
}

pub struct SpecDir(pub tempfile::TempDir);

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

pub fn spec_dir(name: &str) -> SpecDir {
    SpecDir(
        tempfile::Builder::new()
            .prefix(&format!("poet-eval-cli-spec-{name}-"))
            .tempdir()
            .expect("create the spec directory"),
    )
}

pub fn listed_runs(store: &Store) -> usize {
    if !store.path.exists() {
        return 0;
    }
    let listed = store.run(&["--json", "list"], "");
    let value: serde_json::Value = serde_json::from_str(&stdout(&listed)).expect("list is JSON");
    value["runs"].as_array().map_or(0, Vec::len)
}

/// Records one run with a `memory` observation that was predicted and then measured.
pub fn record_prediction(store: &Store, group: &str, predicted: f64, measured: f64) {
    let run = format!(
        r#"{{"measurement":"fit","group":"{group}","observations":[{{"name":"memory","kind":"predicted","predicted":{predicted},"measured":{measured},"unit":"GB"}}]}}"#
    );
    let output = store.run(&["record"], &run);
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
}

pub fn read_predictions(store: &Store, command: &str, extra: &[&str]) -> std::process::Output {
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

/// Runs a spec and returns its batch, from the JSON answer.
pub fn spec_batch(store: &Store, spec: &std::path::Path) -> String {
    let ran = store.run(&["--json", "spec", "run", spec.to_str().unwrap()], "");
    assert_eq!(code(&ran), Some(0), "{}", stderr(&ran));
    assert_matches(&schema_document(), "spec_run", &stdout(&ran));
    json_of(&stdout(&ran))["batch"]
        .as_str()
        .unwrap()
        .to_string()
}

/// Follows the background job `id` with `status` until it has ended, and returns it. Fails after
/// 60 seconds, polling every 100 milliseconds.
#[cfg(unix)]
pub fn wait_for_job(store: &Store, id: &str) -> serde_json::Value {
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

/// A store with two measurements: `m` with runs that passed and failed in groups `a` and `b`, and
/// `other` with one run.
pub fn store_of_two_measurements(name: &str) -> Store {
    let store = Store::new(name);
    store.record_with_completed("a", 1.0, true);
    store.record_with_completed("a", 2.0, true);
    store.record_with_completed("b", 9.0, false);
    store.record_ms("other", "x", 5.0);
    store
}

/// Records one run of the measurement `probe` in `group`, with the text observation `outcome`.
pub fn record_outcome(store: &Store, group: &str, outcome: &str) {
    let run = format!(
        r#"{{"measurement":"probe","group":"{group}","observations":[{{"name":"outcome","kind":"text","value":"{outcome}"}}]}}"#
    );
    let output = store.run(&["record"], &run);
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
}

/// `fast` (1 to 3 ms) and `slow` (10 to 12 ms) apart, and `near` (2.5 to 4.5 ms) overlapping `fast`.
pub fn store_for_required(name: &str) -> Store {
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
