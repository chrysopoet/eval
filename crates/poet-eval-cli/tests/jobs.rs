//! End-to-end tests for background `spec run --background` jobs and `status`.

mod common;

#[cfg(unix)]
use std::path::PathBuf;
#[cfg(unix)]
use std::process::Command;

use common::*;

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

/// `status` lists the ten newest jobs, the newest first, and `--all` every one; a job that wrote
/// no batch has no counts, and its text says so.
#[test]
fn status_lists_the_jobs_newest_first_at_most_ten_unless_all() {
    let dir = tempfile::Builder::new()
        .prefix("poet-eval-status-")
        .tempdir()
        .unwrap();
    let folder = dir.path();
    let jobs = folder.join("poet-eval.db.jobs");
    std::fs::create_dir_all(&jobs).unwrap();
    let store = Store::at(folder.join("poet-eval.db"));
    let ids: Vec<String> = (1..=12)
        .map(|day| format!("202612{day:02}T120000-aaaa-{day}"))
        .collect();
    poet_eval_sqlite::SqliteStore::open(&store.path).unwrap();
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
    struct Cleanup {
        release: PathBuf,
        child_pid: PathBuf,
        worker_pid: Option<u32>,
    }

    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::write(&self.release, "");
            if let Some(pid) = std::fs::read_to_string(&self.child_pid)
                .ok()
                .and_then(|text| text.trim().parse::<u32>().ok())
            {
                let _ = Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .stderr(std::process::Stdio::null())
                    .status();
            }
            if let Some(pid) = self.worker_pid {
                let _ = Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .stderr(std::process::Stdio::null())
                    .status();
            }
        }
    }

    let machine = Machine::new("worker-lock");
    let project = machine.folder("project");
    machine.init(&project, "project");
    let mut cleanup = Cleanup {
        release: project.join("release"),
        child_pid: project.join("child.pid"),
        worker_pid: None,
    };
    let file = project.join("job.toml");
    std::fs::write(
        &file,
        r#"spec=1
measurement="worker"
command=["sh","-c","if test -e first; then echo $$ > child.pid; touch waiting; i=0; while test ! -e release && test $i -lt 300; do sleep 0.05; i=$((i+1)); done; else touch first; fi"]
repeat=2
timeout="10s"
output="none"
"#,
    )
    .unwrap();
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
    let child_pid = std::fs::read_to_string(&cleanup.child_pid)
        .unwrap()
        .trim()
        .parse::<u32>()
        .unwrap();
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
        Err(poet_workspace::Error::InUse { .. })
    ));
    assert!(matches!(
        machine.room().delete("project"),
        Err(poet_workspace::Error::InUse { .. })
    ));
    let ready = PathBuf::from(job["log"].as_str().unwrap()).with_extension("ready");
    let pid = std::fs::read_to_string(ready)
        .unwrap()
        .trim()
        .parse::<u32>()
        .unwrap();
    cleanup.worker_pid = Some(pid);
    assert!(Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .unwrap()
        .success());
    cleanup.worker_pid = None;
    std::fs::write(&cleanup.release, "").unwrap();
    let child_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while Command::new("kill")
        .args(["-0", &child_pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        assert!(
            std::time::Instant::now() < child_deadline,
            "child shell {child_pid} did not exit after release"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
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
