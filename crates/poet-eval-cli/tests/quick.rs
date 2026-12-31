mod common;

use std::process::Command;

use common::{assert_matches, code, exiting, json_of, schema_document, stderr, stdout, Machine};

#[cfg(unix)]
#[test]
fn quick_compares_two_shell_commands_with_zero_config() {
    let machine = Machine::new("quick-zero-config");
    let dir = machine.folder("empty");

    // No workspace initialized, no --db, no TOML spec.
    let output = machine.run(&dir, &["quick", "--runs", "5", "sleep 0.025", "true"], "");
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("sleep 0.025"), "{text}");
    assert!(text.contains("true"), "{text}");
    assert!(text.contains("difference of medians"), "{text}");
    assert!(text.contains("verdict: true is better"), "{text}");

    // Zero-config quick mode must not create any workspace or database.
    assert!(machine.workspaces().is_empty());
}

#[cfg(unix)]
#[test]
fn quick_json_matches_compare_schema_and_supports_warmup() {
    let machine = Machine::new("quick-json");
    let dir = machine.folder("empty");

    let output = machine.run(
        &dir,
        &[
            "--json",
            "quick",
            "--runs",
            "5",
            "--warmup",
            "1",
            "sleep 0.025",
            "true",
        ],
        "",
    );
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    assert_matches(&schema_document(), "compare", &text);

    let value = json_of(&text);
    assert_eq!(value["observation"], "wall_time");
    assert_eq!(value["kind"], "number");
    assert_eq!(value["a"]["group"], "sleep 0.025");
    assert_eq!(value["a"]["runs"], 5);
    assert_eq!(value["b"]["group"], "true");
    assert_eq!(value["b"]["runs"], 5);
    assert_eq!(value["better"], "true");
    assert_eq!(value["within_spread"], false);
}

#[test]
fn quick_with_identical_commands_falls_back_to_a_and_b_labels() {
    let machine = Machine::new("quick-same-cmd");
    let dir = machine.folder("empty");

    let cmd = exiting(0);
    let output = machine.run(&dir, &["--json", "quick", "--runs", "2", &cmd, &cmd], "");
    assert_eq!(code(&output), Some(0), "{}", stderr(&output));
    let value = json_of(&stdout(&output));
    assert_eq!(value["a"]["group"], "a");
    assert_eq!(value["b"]["group"], "b");
}

#[test]
fn quick_fails_with_exit_1_when_a_command_exits_nonzero() {
    let output = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
        .args(["--json", "quick", "--runs", "2", &exiting(0), &exiting(3)])
        .output()
        .expect("run poet-eval");
    assert_eq!(code(&output), Some(1), "{}", stderr(&output));
    let err = json_of(&stderr(&output));
    assert_eq!(err["error"]["code"], "command_failed");
}

#[test]
fn quick_rejects_empty_command_and_zero_runs() {
    let empty = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
        .args(["--json", "quick", "   ", &exiting(0)])
        .output()
        .expect("run poet-eval");
    assert_eq!(code(&empty), Some(2), "{}", stderr(&empty));
    assert_eq!(json_of(&stderr(&empty))["error"]["code"], "usage");

    let zero = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
        .args(["--json", "quick", "--runs", "0", &exiting(0), &exiting(0)])
        .output()
        .expect("run poet-eval");
    assert_eq!(code(&zero), Some(2), "{}", stderr(&zero));
    assert_eq!(json_of(&stderr(&zero))["error"]["code"], "usage");
}
