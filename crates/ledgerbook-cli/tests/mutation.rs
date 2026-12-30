//! End-to-end tests for `tag`, `rm`, `--dry-run`/`--expect`, and cross-workspace batch hints.

mod common;

use common::*;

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
