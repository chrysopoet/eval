//! End-to-end tests for store resolution, workspaces, migrations, security, schema, and CLI rules.

mod common;

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use common::*;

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
    assert!(!m.home.join(".chrysopoet/workspaces/app/poet-eval").exists());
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
    let file = |name: &str| root.join(name).join("poet-eval/poet-eval.db");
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
    assert!(!root.join("empty/poet-eval").exists());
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
        .join(".chrysopoet/workspaces/anvil/poet-eval/poet-eval.db");
    assert!(file.is_file(), "no store at {}", file.display());
    assert!(
        !folder.join("poet-eval.db").exists(),
        "nothing is written in the workspace"
    );
    let below = machine.folder("projects/anvil/src");
    assert!(stdout(&machine.run(&below, &["list"], "")).contains("x=pass"));
}

#[test]
fn without_a_workspace_commands_say_to_run_poet_workspace_init_and_create_nothing() {
    let machine = Machine::new("no-workspace");
    let folder = machine.folder("projects/anvil");
    for args in [&["record"][..], &["list"], &["show", "1"]] {
        let refused = machine.run(&folder, args, "y\nmine\n");
        assert_eq!(code(&refused), Some(2), "{args:?}");
        assert!(
            stderr(&refused).contains("run `poet-workspace init` to create one, or use --db"),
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
fn a_workspace_renamed_with_poet_workspace_keeps_poet_evals_data() {
    let machine = Machine::new("renamed");
    let folder = machine.folder("projects/anvil");
    machine.init(&folder, "anvil");
    assert_eq!(code(&machine.run(&folder, &["record"], FLAG_RUN)), Some(0));
    machine.room().rename("anvil", "forge").unwrap();
    assert_eq!(machine.workspaces(), ["forge"]);
    assert!(stdout(&machine.run(&folder, &["list"], "")).contains("x=pass"));
}

// ---- Principle 0005: command-line rules ----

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
fn an_error_is_one_line_and_with_json_has_a_stable_code() {
    let store = Store::new("json-errors");
    let plain = store.run(&["record"], "{not json");
    assert_eq!(code(&plain), Some(2));
    let line = stderr(&plain);
    assert_eq!(line.lines().count(), 1, "{line:?}");
    assert!(line.starts_with("poet-eval: "), "{line:?}");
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
            line.starts_with("poet-eval: ") && line.contains("--help"),
            "{args:?}: {line:?}"
        );
    }
    let as_json = store.run(&["frobnicate", "--json"], "");
    assert_eq!(code(&as_json), Some(2));
    assert_eq!(json_of(&stderr(&as_json))["error"]["code"], "usage");

    let bare = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
        .env_remove("POET_EVAL_DB")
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
        let help = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
            .arg(flag)
            .output()
            .unwrap();
        assert_eq!(help.status.code(), Some(0), "{flag}");
        assert!(stdout(&help).contains("Usage"), "{flag}");
    }
    for flag in ["--version", "-V"] {
        let version = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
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
    let status = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
        .arg("--db")
        .arg(&store.path)
        .arg("list")
        .stdout(writer)
        .stderr(Stdio::null())
        .status()
        .expect("run poet-eval");
    assert_eq!(status.code(), Some(141));
}

#[test]
fn schema_prints_the_same_document_in_text_and_json_form() {
    let text = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
        .arg("schema")
        .output()
        .expect("start poet-eval");
    let json = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
        .args(["schema", "--json"])
        .output()
        .expect("start poet-eval");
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
    let document = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
        .arg("schema")
        .output()
        .expect("start poet-eval");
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
        let help = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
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
        let help = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
            .args(path)
            .arg("--help")
            .output()
            .unwrap();
        let text = stdout(&help);
        assert!(!text.contains("ADR"), "{path:?}: {text}");
    }
    check(&[]);
    for path in [
        &["quick"][..],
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
            .contains("poet-eval migrate"),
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
fn migrate_refuses_dry_run_with_backup() {
    let store = Store::new("migrate-conflict");
    let backup_path = store.path.with_extension("custom.bak");
    let refused = store.run(
        &[
            "migrate",
            "--dry-run",
            "--backup",
            backup_path.to_str().unwrap(),
        ],
        "",
    );
    assert_eq!(code(&refused), Some(2), "{}", stderr(&refused));
    assert!(stdout(&refused).is_empty());
    assert!(
        stderr(&refused).contains("--dry-run") && stderr(&refused).contains("--backup"),
        "{}",
        stderr(&refused)
    );
    assert!(!backup_path.exists());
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
        let missing = store.run(&["run", "--", "poet-eval-no-such-program-here", SECRET], "");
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

    /// The data directories poet-eval makes, and the store file in them, are for the owner only.
    #[test]
    fn the_data_directories_and_the_store_are_private_to_the_owner() {
        let dir = tempfile::Builder::new()
            .prefix("poet-eval-cli-private-")
            .tempdir()
            .unwrap();
        let home = dir.path().to_path_buf();
        let project = home.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let run = |args: &[&str], stdin: &str| {
            let mut child = Command::new(env!("CARGO_BIN_EXE_poet-eval"))
                .args(args)
                .current_dir(&project)
                .env("HOME", &home)
                .env_remove("POET_EVAL_DB")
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
        let place = poet_workspace_fs::Place {
            home: home.clone(),
            real_home: home.clone(),
            working_dir: project.clone(),
        };
        poet_workspace_fs::workroom(&place)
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
            (workspace.join("poet-eval"), 0o700, "the product's folder"),
            (
                workspace.join("poet-eval/poet-eval.db"),
                0o600,
                "the store file",
            ),
        ] {
            assert_eq!(mode(&path), expected, "{what}");
        }
    }
}
