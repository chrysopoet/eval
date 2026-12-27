//! Exercise the real process adapter on Windows and Unix without signalling the
//! test console. The flag is the one the CLI sets on an interrupt.
use ledgerbook_runner::{HttpClient, HttpReply, Request, Runner, RunnerError};
use ledgerbook_spec::Spec;
use ledgerbook_testkit::InMemoryStore;
use sequester_process::System;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(20);

// The service has no environment overrides. Pass a unique absolute marker
// path as a libtest exclusion, which cannot match the fixture's test name.
#[test]
#[ignore = "subprocess fixture"]
fn hold_lock() {
    let Some(path) = std::env::args_os().skip_while(|a| a != "--skip").nth(1) else {
        return;
    };
    let path = PathBuf::from(path);
    assert!(path.is_absolute());
    let file = File::create_new(&path).unwrap();
    file.lock().unwrap();
    if path.extension().is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "hold_lock", "--skip"])
            .arg(path.with_extension("child"))
            .status()
            .unwrap();
        assert!(status.success());
    } else {
        // Bound the lifetime even if cleanup breaks.
        std::thread::sleep(Duration::from_secs(60));
    }
}

fn held(path: &Path) -> bool {
    match File::options().read(true).write(true).open(path) {
        Ok(file) => match file.try_lock() {
            Ok(()) => false,
            Err(std::fs::TryLockError::WouldBlock) => true,
            Err(error) => panic!("checking {}: {error}", path.display()),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => panic!("opening {}: {error}", path.display()),
    }
}

fn wait_for(condition: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !condition() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(POLL);
    }
    true
}

struct Ready<'a> {
    child: PathBuf,
    interrupt: Option<&'a AtomicBool>,
}

impl HttpClient for Ready<'_> {
    fn send(&self, _: &Request, _: Duration) -> std::io::Result<HttpReply> {
        let ready = held(&self.child);
        if let Some(flag) = self.interrupt.filter(|_| ready) {
            flag.store(true, Ordering::SeqCst);
        }
        Ok(HttpReply {
            status: if ready && self.interrupt.is_none() {
                200
            } else {
                503
            },
            first_byte: Duration::ZERO,
            total: Duration::ZERO,
        })
    }
}

#[test]
fn interruption_stops_both_the_command_and_service_process_trees() {
    interrupt_run(false);
}

#[test]
fn interruption_during_readiness_stops_the_service_before_the_command_starts() {
    interrupt_run(true);
}

#[cfg(target_os = "linux")]
#[test]
fn killing_ledgerbook_ends_its_direct_command_and_service() {
    let dir = tempfile::tempdir().unwrap();
    let exe = std::env::current_exe().unwrap();
    // The extension makes hold_lock run without a grandchild.
    let marker = dir.path().join("direct.lock");
    let args = ["--ignored", "--exact", "hold_lock", "--skip"];
    let mut run = Command::new(env!("CARGO_BIN_EXE_ledgerbook"));
    run.args(["run", "--"]).arg(&exe).args(args).arg(&marker);
    kill_launcher(run, &marker);

    let service = dir.path().join("service.lock");
    let spec = dir.path().join("service.toml");
    // Hold the readiness port without answering. The service must stay up
    // through readiness until we kill the CLI.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let command = serde_json::json!([exe, "--ignored", "--exact", "hold_lock", "--skip", service]);
    std::fs::write(
        &spec,
        format!(
            r#"spec = 1
measurement = "parent"
command = ["false"]
output = "none"
timeout = "45s"
repeat = 1
[service]
command = {command}
ready = "http://{address}/health"
ready_timeout = "30s"
lifetime = "cell"
[grid]
"#
        ),
    )
    .unwrap();
    let mut batch = Command::new(env!("CARGO_BIN_EXE_ledgerbook"));
    batch.args(["spec", "run"]).arg(spec);
    kill_launcher(batch, &service);
}

#[cfg(target_os = "linux")]
fn kill_launcher(mut command: Command, marker: &Path) {
    let mut parent = command
        .env("LEDGERBOOK_DB", marker.with_extension("db"))
        .spawn()
        .unwrap();
    let started = wait_for(|| held(marker));
    parent.kill().unwrap();
    assert!(!parent.wait().unwrap().success());
    assert!(started, "direct child never took the lock");
    assert!(wait_for(|| !held(marker)), "direct child survived SIGKILL");
}

fn interrupt_run(during_readiness: bool) {
    let dir = tempfile::tempdir().unwrap();
    let service = dir.path().join("service");
    let command = dir.path().join("command");
    let paths = [
        service.clone(),
        service.with_extension("child"),
        command.clone(),
        command.with_extension("child"),
    ];
    let exe = std::env::current_exe().unwrap();
    let argv =
        |path: &Path| serde_json::json!([exe, "--ignored", "--exact", "hold_lock", "--skip", path]);
    let spec = Spec::parse(&format!(
        r#"spec = 1
measurement = "interrupt"
command = {}
output = "none"
timeout = "45s"
repeat = 1
[service]
command = {}
ready = "http://127.0.0.1/health"
ready_timeout = "30s"
lifetime = "cell"
[grid]
"#,
        argv(&command),
        argv(&service)
    ))
    .unwrap();
    let flag = Arc::new(AtomicBool::new(false));
    let program = System::new(flag.clone());
    let runner = Runner {
        program: &program,
        clock: &|| 1,
        machine: Default::default(),
        spec_sha256: "0".repeat(64),
        http: &Ready {
            child: service.with_extension("child"),
            interrupt: during_readiness.then_some(&flag),
        },
        poll: POLL,
        interrupted: &|| flag.load(Ordering::SeqCst),
        batch: "interrupt".into(),
        seed: 1,
        spec_dir: None,
    };
    let run = || runner.run(&spec, &mut InMemoryStore::default(), &mut |_| {});
    let result = std::thread::scope(|scope| {
        if during_readiness {
            let result = run();
            assert!(service.exists() && paths[1].exists());
            assert!(!command.exists());
            return result;
        }
        let interrupt = scope.spawn(|| {
            let started = wait_for(|| paths.iter().all(|p| held(p)));
            flag.store(true, Ordering::SeqCst);
            started
        });
        let result = run();
        assert!(
            interrupt.join().unwrap(),
            "processes did not start: {result:?}"
        );
        result
    });
    assert!(
        matches!(result, Err(RunnerError::Interrupted)),
        "{result:?}"
    );
    assert!(
        wait_for(|| paths.iter().all(|p| !held(p))),
        "surviving process"
    );
}
