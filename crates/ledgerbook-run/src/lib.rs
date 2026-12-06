//! The command adapter of ledgerbook (ADR 0005, ADR 0022). A measurement is a command that prints one
//! run as JSON on standard output. [`measure`] runs the command through ampoule's
//! [`Program`] port, reads the run and adds the program as the condition `command`. It records
//! nothing itself. Starting, waiting for and stopping programs is ampoule's.

// Every public item is documented: a product that depends on ledgerbook reads this API in rustdoc.
#![warn(missing_docs)]

use std::ffi::OsString;
use std::fmt;

use ampoule::{Program, Start};
use ledgerbook::domain::{Conditions, RunData};
use ledgerbook_json::{run_data_from_json, JsonError};

/// The conditions of the machine, which every run has whoever records it: the operating system, the
/// architecture, and the version of ledgerbook.
pub fn machine_conditions() -> Conditions {
    [
        ("os", std::env::consts::OS),
        ("arch", std::env::consts::ARCH),
        ("ledgerbook_version", env!("CARGO_PKG_VERSION")),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .collect()
}

/// More of the machine's conditions (ADR 0026), read where the system offers them and left out where
/// it does not: `cpu` (the processor's name), `cpus` (logical processors), `memory_bytes` and
/// `os_version`. On macOS they come from `sysctl` and `sw_vers`, started through `program`; on Linux
/// from `/proc/cpuinfo`, `/proc/meminfo` and `/etc/os-release`. A failure leaves a condition out:
/// it never fails a measurement.
pub fn machine_details(program: &dyn Program) -> Conditions {
    let mut found = Conditions::new();
    if let Ok(cpus) = std::thread::available_parallelism() {
        found.insert("cpus".to_string(), cpus.get().to_string());
    }
    let run = |argv: &[&str]| -> Option<String> {
        let argv: Vec<std::ffi::OsString> = argv.iter().map(std::ffi::OsString::from).collect();
        let execution = Start::from_argv(&argv)
            .and_then(|start| program.execute(&start, Some(std::time::Duration::from_secs(5))))
            .ok()?;
        let text = String::from_utf8_lossy(&execution.stdout)
            .trim()
            .to_string();
        (execution.code == Some(0) && !text.is_empty()).then_some(text)
    };
    if cfg!(target_os = "macos") {
        let pairs = [
            ("cpu", run(&["sysctl", "-n", "machdep.cpu.brand_string"])),
            ("memory_bytes", run(&["sysctl", "-n", "hw.memsize"])),
            ("os_version", run(&["sw_vers", "-productVersion"])),
        ];
        for (key, value) in pairs {
            if let Some(value) = value {
                found.insert(key.to_string(), value);
            }
        }
    } else if cfg!(target_os = "linux") {
        let read = |path: &str| std::fs::read_to_string(path).ok();
        if let Some(cpu) = read("/proc/cpuinfo").and_then(|text| field(&text, "model name", ':')) {
            found.insert("cpu".to_string(), cpu);
        }
        if let Some(kib) = read("/proc/meminfo")
            .and_then(|text| field(&text, "MemTotal", ':'))
            .and_then(|value| value.trim_end_matches("kB").trim().parse::<u64>().ok())
        {
            found.insert("memory_bytes".to_string(), (kib * 1024).to_string());
        }
        if let Some(name) =
            read("/etc/os-release").and_then(|text| field(&text, "PRETTY_NAME", '='))
        {
            found.insert("os_version".to_string(), name.trim_matches('"').to_string());
        }
    }
    found
}

/// The value of the first line `KEY<sep>VALUE` of `text`, trimmed.
fn field(text: &str, key: &str, separator: char) -> Option<String> {
    text.lines().find_map(|line| {
        let (name, value) = line.split_once(separator)?;
        (name.trim() == key).then(|| value.trim().to_string())
    })
}

/// Reads a run from a command's standard output. The output must be UTF-8 text in the JSON form.
pub fn read_run(stdout: &[u8], recorded_at_ms: i64) -> Result<RunData, JsonError> {
    let text = std::str::from_utf8(stdout)
        .map_err(|error| JsonError::Malformed(format!("the output is not UTF-8 text ({error})")))?;
    run_data_from_json(text, recorded_at_ms)
}

#[derive(Debug)]
/// Why a measurement command did not give a run.
pub enum MeasureError {
    /// No command was given.
    NoCommand,
    /// The program could not be started, for example because it is not installed.
    NotStarted(ampoule::Error),
    /// The command ran and did not succeed. Nothing is read from its output.
    Failed {
        /// The exit code, or `None` when a signal ended the command.
        code: Option<i32>,
    },
    /// The command's standard output is not a valid run.
    Output(JsonError),
    /// The user interrupted the wait (Ctrl-C). The command was stopped.
    Interrupted,
}

impl fmt::Display for MeasureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoCommand => write!(f, "no command given; write it after --"),
            Self::NotStarted(error) => write!(f, "the command could not be started: {error}"),
            Self::Interrupted => write!(
                f,
                "interrupted; the command was stopped and nothing was recorded"
            ),
            Self::Failed { code: Some(code) } => {
                write!(
                    f,
                    "the command failed with exit code {code}; nothing was recorded"
                )
            }
            Self::Failed { code: None } => {
                write!(
                    f,
                    "the command was killed by a signal; nothing was recorded"
                )
            }
            Self::Output(error) => {
                write!(
                    f,
                    "the command's output is not a run: {error}; nothing was recorded"
                )
            }
        }
    }
}

impl std::error::Error for MeasureError {}

/// Runs the command and reads the run it prints. `recorded_at_ms` is the time the run is stamped
/// with. The command line is the condition `command`, unless the output sets that condition itself.
pub fn measure(
    program: &dyn Program,
    argv: &[OsString],
    recorded_at_ms: i64,
) -> Result<RunData, MeasureError> {
    if argv.is_empty() {
        return Err(MeasureError::NoCommand);
    }
    let execution = Start::from_argv(argv)
        .and_then(|start| program.execute(&start, None))
        .map_err(|error| match error {
            ampoule::Error::Interrupted => MeasureError::Interrupted,
            other => MeasureError::NotStarted(other),
        })?;
    if execution.code != Some(0) {
        return Err(MeasureError::Failed {
            code: execution.code,
        });
    }
    let mut data = read_run(&execution.stdout, recorded_at_ms).map_err(MeasureError::Output)?;
    // Only the program is recorded: its arguments may hold a secret, and what is recorded is stored
    // and shown (ADR 0009). A spec's command is recorded in full, by the runner.
    data.conditions
        .entry("command".to_string())
        .or_insert_with(|| argv[0].to_string_lossy().into_owned());
    Ok(data)
}

/// The command as it would be typed: arguments with spaces or quotes are quoted.
pub fn command_line(argv: &[OsString]) -> String {
    argv.iter()
        .map(|arg| {
            let text = arg.to_string_lossy();
            if text.is_empty() || text.contains([' ', '\t', '"']) {
                format!("\"{}\"", text.replace('"', "\\\""))
            } else {
                text.into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::time::Duration;

    use ampoule::{Error, Execution, Service};

    use super::*;

    /// A program that prints what it is told and exits as it is told, or fails to start.
    struct Fake {
        stdout: Vec<u8>,
        code: Option<i32>,
        start_error: Option<io::ErrorKind>,
    }

    impl Fake {
        fn prints(text: &str) -> Self {
            Fake {
                stdout: text.as_bytes().to_vec(),
                code: Some(0),
                start_error: None,
            }
        }
    }

    impl Program for Fake {
        fn start(&self, _: &Start) -> Result<Box<dyn Service>, Error> {
            Err(Error::Machine(io::Error::from(io::ErrorKind::Unsupported)))
        }

        fn execute(&self, _: &Start, _: Option<Duration>) -> Result<Execution, Error> {
            match self.start_error {
                Some(kind) => Err(Error::not_started(io::Error::from(kind))),
                None => Ok(Execution {
                    stdout: self.stdout.clone(),
                    stderr_tail: Vec::new(),
                    code: self.code,
                    elapsed: Duration::ZERO,
                    timed_out: false,
                    peak_memory: 0,
                }),
            }
        }
    }

    const RUN: &str = r#"{"measurement":"cold-load","group":"g1","observations":[{"name":"prompt_ms","kind":"number","value":8944,"unit":"ms","better":"lower"}]}"#;

    fn argv(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_output_is_read_as_a_run_stamped_with_the_given_time() {
        let data = measure(&Fake::prints(RUN), &argv(&["bench"]), 42).expect("a run");
        assert_eq!(data.measurement, "cold-load");
        assert_eq!(data.group.as_deref(), Some("g1"));
        assert_eq!(data.recorded_at_ms, 42);
        assert_eq!(data.observations.len(), 1);
        assert_eq!(data.raw.as_deref(), Some(RUN));
    }

    #[test]
    fn the_machine_conditions_name_the_system_the_architecture_and_the_version() {
        let conditions = machine_conditions();
        assert_eq!(
            conditions.get("os").map(String::as_str),
            Some(std::env::consts::OS)
        );
        assert_eq!(
            conditions.get("arch").map(String::as_str),
            Some(std::env::consts::ARCH)
        );
        assert_eq!(
            conditions.get("ledgerbook_version").map(String::as_str),
            Some(env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(conditions.len(), 3);
    }

    #[test]
    fn only_the_program_is_recorded_as_the_command_condition_never_its_arguments() {
        let data = measure(
            &Fake::prints(RUN),
            &argv(&["./bench", "--token", "s3cret-value", "a b", ""]),
            0,
        )
        .expect("a run");
        assert_eq!(
            data.conditions.get("command").map(String::as_str),
            Some("./bench")
        );
        let everything = format!("{data:?}");
        assert!(!everything.contains("s3cret-value"), "{everything}");
    }

    #[test]
    fn a_command_condition_in_the_output_is_kept() {
        let text = r#"{"measurement":"m","conditions":{"command":"mine"},"observations":[{"name":"x","kind":"number","value":1,"unit":"s","better":"lower"}]}"#;
        let data = measure(&Fake::prints(text), &argv(&["bench"]), 0).expect("a run");
        assert_eq!(
            data.conditions.get("command").map(String::as_str),
            Some("mine")
        );
    }

    #[test]
    fn no_command_is_refused() {
        let error = measure(&Fake::prints(RUN), &[], 0).unwrap_err();
        assert!(matches!(error, MeasureError::NoCommand), "{error:?}");
    }

    #[test]
    fn a_program_that_cannot_start_is_reported() {
        let fake = Fake {
            stdout: Vec::new(),
            code: None,
            start_error: Some(io::ErrorKind::NotFound),
        };
        let error = measure(&fake, &argv(&["missing"]), 0).unwrap_err();
        assert!(
            matches!(
                &error,
                MeasureError::NotStarted(Error::NotStarted {
                    reason: ampoule::NotStarted::NotFound,
                    ..
                })
            ),
            "{error:?}"
        );
    }

    #[test]
    fn a_failing_command_is_reported_and_its_output_is_not_read() {
        let fake = Fake {
            stdout: b"not json".to_vec(),
            code: Some(3),
            start_error: None,
        };
        let error = measure(&fake, &argv(&["bench"]), 0).unwrap_err();
        assert!(
            matches!(error, MeasureError::Failed { code: Some(3) }),
            "{error:?}"
        );
    }

    #[test]
    fn a_command_killed_by_a_signal_is_a_failure() {
        let fake = Fake {
            stdout: RUN.as_bytes().to_vec(),
            code: None,
            start_error: None,
        };
        let error = measure(&fake, &argv(&["bench"]), 0).unwrap_err();
        assert!(
            matches!(error, MeasureError::Failed { code: None }),
            "{error:?}"
        );
    }

    #[test]
    fn output_that_is_not_a_run_is_reported() {
        let error = measure(&Fake::prints("took 8944 ms"), &argv(&["bench"]), 0).unwrap_err();
        assert!(matches!(error, MeasureError::Output(_)), "{error:?}");
    }

    #[test]
    fn output_that_is_not_text_is_reported() {
        let fake = Fake {
            stdout: vec![0xff, 0xfe],
            code: Some(0),
            start_error: None,
        };
        let error = measure(&fake, &argv(&["bench"]), 0).unwrap_err();
        assert!(matches!(error, MeasureError::Output(_)), "{error:?}");
    }

    /// `measure` with ampoule's real adapter: a command's run is read, and its failures are its own.
    mod with_the_system {
        use ampoule_process::System;

        use super::*;

        #[cfg(unix)]
        fn shell(script: &str) -> Vec<OsString> {
            argv(&["sh", "-c", script])
        }

        #[cfg(windows)]
        fn shell(script: &str) -> Vec<OsString> {
            argv(&["cmd", "/C", script])
        }

        #[cfg(unix)]
        fn print(text: &str) -> String {
            format!("printf '%s' '{text}'")
        }

        #[cfg(windows)]
        fn print(text: &str) -> String {
            format!("echo {text}")
        }

        #[test]
        fn a_command_is_run_and_its_run_is_read() {
            let data = measure(&System::default(), &shell(&print(RUN)), 7).expect("a run");
            assert_eq!(data.measurement, "cold-load");
            assert_eq!(data.recorded_at_ms, 7);
        }

        #[test]
        fn a_failing_command_is_reported() {
            let error = measure(&System::default(), &shell("exit 3"), 0).unwrap_err();
            assert!(
                matches!(error, MeasureError::Failed { code: Some(3) }),
                "{error:?}"
            );
        }

        #[test]
        fn a_missing_program_is_reported() {
            let error = measure(
                &System::default(),
                &argv(&["ledgerbook-no-such-program-here"]),
                0,
            )
            .unwrap_err();
            assert!(matches!(error, MeasureError::NotStarted(_)), "{error:?}");
        }

        #[cfg(unix)]
        #[test]
        fn an_interruption_is_its_own_error() {
            use std::sync::atomic::AtomicBool;
            use std::sync::Arc;

            let flag = Arc::new(AtomicBool::new(true));
            let error = measure(&System::new(flag), &shell("sleep 30"), 0).unwrap_err();
            assert!(matches!(error, MeasureError::Interrupted), "{error:?}");
        }
    }
}
