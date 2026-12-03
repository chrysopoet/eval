//! End-to-end tests of the `ledgerbook` binary against a real store file.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

struct Store {
    path: PathBuf,
}

impl Store {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("ledgerbook-cli-{name}-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Store { path }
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
        let _ = std::fs::remove_file(&self.path);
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
    assert!(text.contains("\"measurement\": \"cold-load\""), "{text}");
    assert!(
        text.contains("\"os\""),
        "machine condition is recorded: {text}"
    );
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
        text.starts_with("g1\truns=3\tn=3\tmin=1\tmedian=2\tmax=3\tms (lower is better)"),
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
        text.contains("verdict: fast is better, and the spreads do not overlap"),
        "{text}"
    );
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

/// Runs ledgerbook with no `--db`, from `workspace`, with `home` as the user's home directory.
fn run_in_workspace(
    home: &std::path::Path,
    workspace: &std::path::Path,
    args: &[&str],
    stdin: &str,
) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ledgerbook"))
        .args(args)
        .current_dir(workspace)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env_remove("LEDGERBOOK_DB")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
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

#[test]
fn the_default_store_is_in_the_home_under_the_workspace_name() {
    let root = std::env::temp_dir().join(format!("ledgerbook-home-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let home = root.join("home");
    let workspace = root.join("projects").join("anvil");
    std::fs::create_dir_all(&workspace).unwrap();

    let input = r#"{"measurement":"m","observations":[{"name":"x","kind":"flag","value":true}]}"#;
    let recorded = run_in_workspace(&home, &workspace, &["record"], input);
    assert_eq!(
        code(&recorded),
        Some(0),
        "{}",
        String::from_utf8_lossy(&recorded.stderr)
    );

    let file = home
        .join(".chrysopoet")
        .join("ledgerbook")
        .join("anvil")
        .join("ledgerbook.db");
    assert!(
        file.is_file(),
        "the store was not created at {}",
        file.display()
    );
    assert!(
        !workspace.join("ledgerbook.db").exists(),
        "nothing is written in the workspace itself"
    );

    let listed = run_in_workspace(&home, &workspace, &["list"], "");
    assert!(stdout(&listed).contains("x=pass"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn workspaces_with_different_names_have_separate_stores() {
    let root = std::env::temp_dir().join(format!("ledgerbook-two-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let home = root.join("home");
    let (one, two) = (root.join("one"), root.join("two"));
    std::fs::create_dir_all(&one).unwrap();
    std::fs::create_dir_all(&two).unwrap();

    let input = r#"{"measurement":"m","observations":[{"name":"x","kind":"flag","value":true}]}"#;
    assert_eq!(
        code(&run_in_workspace(&home, &one, &["record"], input)),
        Some(0)
    );
    assert!(
        stdout(&run_in_workspace(&home, &two, &["list"], "")).is_empty(),
        "the other workspace sees nothing"
    );
    let _ = std::fs::remove_dir_all(&root);
}
