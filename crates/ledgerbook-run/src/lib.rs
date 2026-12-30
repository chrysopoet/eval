//! The command adapter of ledgerbook (ADR dz8c, ADR 23x5). A measurement is a command that prints one
//! run as JSON on standard output. [`measure`] runs the command through sequester's
//! [`Program`] port, reads the run and adds the program as the condition `command`. It records
//! nothing itself. Starting, waiting for and stopping programs is sequester's.
//!
//! A command may also print many runs, one JSON document on each line (ADR dz8c). [`LineReader`]
//! splits its output into lines as the output comes, within the limits it is given.

// Every public item is documented: a product that depends on ledgerbook reads this API in rustdoc.
#![warn(missing_docs)]

use std::ffi::OsString;
use std::fmt;

use ledgerbook::domain::{Conditions, RunData};
use ledgerbook_json::{run_data_from_json, JsonError};
use sequester::{Program, Start};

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

/// More of the machine's conditions (ADR yufv), read where the system offers them and left out where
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
            .map(|start| start.stderr(sequester::Stderr::Tail))
            .and_then(|start| program.execute(&start, Some(std::time::Duration::from_secs(5))))
            .ok()?;
        let text = String::from_utf8_lossy(&execution.stdout)
            .trim()
            .to_string();
        (execution.code == Some(0) && !text.is_empty()).then_some(text)
    };
    if cfg!(target_os = "macos") {
        if let Some(combined) = run(&["sysctl", "-n", "machdep.cpu.brand_string", "hw.memsize"]) {
            let mut lines = combined.lines().map(str::trim).filter(|l| !l.is_empty());
            if let Some(cpu) = lines.next() {
                found.insert("cpu".to_string(), cpu.to_string());
            }
            if let Some(mem) = lines.next() {
                found.insert("memory_bytes".to_string(), mem.to_string());
            }
        }
        if let Some(version) = run(&["sw_vers", "-productVersion"]) {
            found.insert("os_version".to_string(), version);
        }
    } else if cfg!(target_os = "linux") {
        let read = |path: &str| std::fs::read_to_string(path).ok();
        if let Some(cpu) = read("/proc/cpuinfo").and_then(|text| linux_cpu_name(&text)) {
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

/// Extracts a human-readable CPU identifier from Linux `/proc/cpuinfo`, supporting x86 (`model name`)
/// as well as aarch64/ARM boards (`Model`, `Hardware`, `Processor`, or `CPU implementer` + `CPU part`).
fn linux_cpu_name(cpuinfo: &str) -> Option<String> {
    for key in ["model name", "Model", "Hardware", "Processor"] {
        if let Some(value) = field(cpuinfo, key, ':').filter(|v| !v.is_empty()) {
            return Some(value);
        }
    }
    let implementer = field(cpuinfo, "CPU implementer", ':').filter(|v| !v.is_empty());
    let part = field(cpuinfo, "CPU part", ':').filter(|v| !v.is_empty());
    match (implementer, part) {
        (Some(imp), Some(part)) => Some(format!("arm-{imp}-{part}")),
        (Some(imp), None) => Some(format!("arm-{imp}")),
        (None, Some(part)) => Some(format!("arm-{part}")),
        (None, None) => None,
    }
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
    if text.trim().is_empty() {
        return Err(JsonError::Malformed(
            "standard output was empty (expected a JSON run)".to_string(),
        ));
    }
    run_data_from_json(text, recorded_at_ms)
}

/// Why the lines of a command's output stopped being read (ADR dz8c).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineLimit {
    /// The output had more non-empty lines than the limit; the ones up to it were read.
    TooMany {
        /// The most lines that are read.
        limit: usize,
    },
    /// A line was longer than the limit, in bytes, its newline left out.
    TooLong {
        /// The line's number, from 1, counting empty lines.
        line: usize,
        /// The most bytes a line may hold.
        limit: usize,
    },
}

impl fmt::Display for LineLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooMany { limit } => write!(
                f,
                "the command printed more than {limit} lines; the output was read up to the limit"
            ),
            Self::TooLong { line, limit } => write!(
                f,
                "line {line} is longer than {limit} bytes; the output was read up to it"
            ),
        }
    }
}

/// Splits a command's standard output into lines as it comes (ADR dz8c). A line ends with `\n`,
/// and a `\r` before it is left out; the last line needs no newline. Each non-empty line is handed
/// with its number, from 1, counting empty lines, so the number is the line's place in the output.
/// A line of only spaces and tabs is empty. Past either limit the reader stops: it hands nothing
/// more, and [`LineReader::finish`] names the limit.
#[derive(Debug)]
pub struct LineReader {
    partial: Vec<u8>,
    number: usize,
    handed: usize,
    max_lines: usize,
    max_line_bytes: usize,
    stopped: Option<LineLimit>,
}

impl LineReader {
    /// A reader that hands at most `max_lines` lines of at most `max_line_bytes` bytes each.
    pub fn new(max_lines: usize, max_line_bytes: usize) -> LineReader {
        LineReader {
            partial: Vec::new(),
            number: 0,
            handed: 0,
            max_lines,
            max_line_bytes,
            stopped: None,
        }
    }

    /// Reads the next bytes of the output, in pieces of any size, and hands `line` each line they
    /// complete. Oversized lines are rejected before copying into the internal buffer, and
    /// contiguous complete lines are handed zero-copy directly from `bytes`.
    pub fn feed(&mut self, mut bytes: &[u8], line: &mut dyn FnMut(usize, &[u8])) {
        while self.stopped.is_none() && !bytes.is_empty() {
            match bytes.iter().position(|byte| *byte == b'\n') {
                Some(at) => {
                    let segment = &bytes[..at];
                    bytes = &bytes[at + 1..];
                    if self.partial.is_empty() {
                        let text = segment.strip_suffix(b"\r").unwrap_or(segment);
                        self.emit_line(text, line);
                    } else {
                        let has_cr = segment.last() == Some(&b'\r')
                            || (segment.is_empty() && self.partial.last() == Some(&b'\r'));
                        let trimmed_len = self.partial.len() + segment.len() - usize::from(has_cr);
                        if trimmed_len > self.max_line_bytes {
                            self.number += 1;
                            self.stopped = Some(LineLimit::TooLong {
                                line: self.number,
                                limit: self.max_line_bytes,
                            });
                            self.partial.clear();
                            return;
                        }
                        self.partial.extend_from_slice(segment);
                        self.end_line(line);
                    }
                }
                None => {
                    // One byte more than the limit is held, for a `\r` that may come before `\n`.
                    if self.partial.len() + bytes.len() > self.max_line_bytes + 1 {
                        self.stopped = Some(LineLimit::TooLong {
                            line: self.number + 1,
                            limit: self.max_line_bytes,
                        });
                        self.partial.clear();
                    } else {
                        self.partial.extend_from_slice(bytes);
                    }
                    return;
                }
            }
        }
    }

    /// The end of the output: hands the last line when it has no newline, and says which limit
    /// stopped the reading, if one did.
    pub fn finish(&mut self, line: &mut dyn FnMut(usize, &[u8])) -> Option<LineLimit> {
        if self.stopped.is_none() && !self.partial.is_empty() {
            self.end_line(line);
        }
        self.stopped
    }

    /// The limit that stopped the reading, if one did, without handing the last line.
    pub fn stopped(&self) -> Option<LineLimit> {
        self.stopped
    }

    /// Emits a single complete line slice (already stripped of trailing `\r`).
    fn emit_line(&mut self, text: &[u8], line: &mut dyn FnMut(usize, &[u8])) {
        self.number += 1;
        if text.len() > self.max_line_bytes {
            self.stopped = Some(LineLimit::TooLong {
                line: self.number,
                limit: self.max_line_bytes,
            });
        } else if text.iter().any(|byte| !matches!(byte, b' ' | b'\t')) {
            if self.handed == self.max_lines {
                self.stopped = Some(LineLimit::TooMany {
                    limit: self.max_lines,
                });
            } else {
                self.handed += 1;
                line(self.number, text);
            }
        }
    }

    /// The line held in `partial` has ended: hand it, unless it is empty or past a limit.
    fn end_line(&mut self, line: &mut dyn FnMut(usize, &[u8])) {
        let mut owned = std::mem::take(&mut self.partial);
        let text = owned.strip_suffix(b"\r").unwrap_or(&owned);
        self.emit_line(text, line);
        owned.clear();
        self.partial = owned;
    }
}

#[derive(Debug)]
/// Why a measurement command did not give a run.
pub enum MeasureError {
    /// No command was given.
    NoCommand,
    /// The program could not be started, for example because it is not installed.
    NotStarted(sequester::Error),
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
            sequester::Error::Interrupted => MeasureError::Interrupted,
            other => MeasureError::NotStarted(other),
        })?;
    if execution.code != Some(0) {
        return Err(MeasureError::Failed {
            code: execution.code,
        });
    }
    let mut data = read_run(&execution.stdout, recorded_at_ms).map_err(MeasureError::Output)?;
    // Only the program is recorded: its arguments may hold a secret, and what is recorded is stored
    // and shown (ADR tgwx). A spec's command is recorded in full, by the runner.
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

    use sequester::{Error, Execution, Service};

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
                    peak_memory: None,
                    tree_peak_footprint: None,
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
                    reason: sequester::NotStarted::NotFound,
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

    /// Every line a reader hands, with its number, for the output given in pieces.
    fn lines_of(
        pieces: &[&[u8]],
        max_lines: usize,
        max_bytes: usize,
    ) -> (Vec<(usize, String)>, Option<LineLimit>) {
        let mut reader = LineReader::new(max_lines, max_bytes);
        let mut lines = Vec::new();
        let mut each = |number: usize, text: &[u8]| {
            lines.push((number, String::from_utf8_lossy(text).into_owned()))
        };
        for piece in pieces {
            reader.feed(piece, &mut each);
        }
        let limit = reader.finish(&mut each);
        (lines, limit)
    }

    #[test]
    fn lines_are_handed_with_their_number_and_empty_lines_are_counted_but_not_handed() {
        let (lines, limit) = lines_of(
            &[b"{\"a\":1}\n\n  \t\r\n{\"b\":2}\r\n{\"c\"", b":3}"],
            10,
            100,
        );
        assert_eq!(
            lines,
            [
                (1, "{\"a\":1}".to_string()),
                (4, "{\"b\":2}".to_string()),
                (5, "{\"c\":3}".to_string())
            ]
        );
        assert_eq!(limit, None);
    }

    #[test]
    fn a_line_split_over_many_pieces_is_one_line() {
        let text = b"first\nsecond line\n";
        let pieces: Vec<&[u8]> = text.chunks(1).collect();
        let (lines, _) = lines_of(&pieces, 10, 100);
        assert_eq!(
            lines,
            [(1, "first".to_string()), (2, "second line".to_string())]
        );
    }

    #[test]
    fn the_limit_on_lines_stops_the_reading_after_the_last_line_it_allows() {
        let (lines, limit) = lines_of(&[b"a\nb\n\nc\nd\n"], 2, 100);
        assert_eq!(lines, [(1, "a".to_string()), (2, "b".to_string())]);
        assert_eq!(limit, Some(LineLimit::TooMany { limit: 2 }));
        let (lines, limit) = lines_of(&[b"a\nb\n\n"], 2, 100);
        assert_eq!(lines.len(), 2);
        assert_eq!(limit, None, "exactly the limit, then empty lines");
    }

    #[test]
    fn a_line_over_the_limit_stops_the_reading_and_is_named() {
        let (lines, limit) = lines_of(&[b"ok\n12345\nnever\n"], 10, 4);
        assert_eq!(lines, [(1, "ok".to_string())]);
        assert_eq!(limit, Some(LineLimit::TooLong { line: 2, limit: 4 }));
        let (_, limit) = lines_of(&[b"ok\n1234", b"5"], 10, 4);
        assert_eq!(
            limit,
            Some(LineLimit::TooLong { line: 2, limit: 4 }),
            "without a newline"
        );
        let (_, limit) = lines_of(&[b"ok\n12", b"34567"], 10, 4);
        assert_eq!(
            limit,
            Some(LineLimit::TooLong { line: 2, limit: 4 }),
            "while it comes"
        );
        let (lines, limit) = lines_of(&[b"1234\r\n1234"], 10, 4);
        assert_eq!(
            lines.len(),
            2,
            "exactly the limit, with and without a carriage return"
        );
        assert_eq!(limit, None);
        assert!(LineLimit::TooLong { line: 2, limit: 4 }
            .to_string()
            .contains("line 2"));
        assert!(LineLimit::TooMany { limit: 3 }
            .to_string()
            .contains("3 lines"));
    }

    /// `measure` with sequester's real adapter: a command's run is read, and its failures are its own.
    mod with_the_system {
        use sequester_process::System;

        use super::*;

        #[cfg(unix)]
        fn shell(script: &str) -> Vec<OsString> {
            argv(&["sh", "-c", script])
        }

        #[cfg(windows)]
        fn shell(script: &str) -> Vec<OsString> {
            argv(&["cmd", "/C", script])
        }

        /// A command line that prints `text` on standard output.
        struct Printing {
            argv: Vec<OsString>,
            /// On Windows the text is in this file, removed on drop: a quote in an argument
            /// reaches `cmd` escaped as `\"`, which `echo` prints as it is.
            #[cfg(windows)]
            _file: tempfile::NamedTempFile,
        }

        impl Printing {
            #[cfg(unix)]
            fn new(text: &str) -> Self {
                Printing {
                    argv: shell(&format!("printf '%s' '{text}'")),
                }
            }

            #[cfg(windows)]
            fn new(text: &str) -> Self {
                use std::io::Write;
                let mut file = tempfile::Builder::new()
                    .prefix("ledgerbook-run-test-")
                    .suffix(".txt")
                    .tempfile()
                    .expect("create temporary text file");
                file.write_all(text.as_bytes())
                    .expect("write the text to print");
                file.flush().expect("flush text file");
                let path = file.path().to_str().expect("a temporary path in UTF-8");
                Printing {
                    argv: argv(&["cmd", "/C", "type", path]),
                    _file: file,
                }
            }
        }

        #[test]
        fn a_command_is_run_and_its_run_is_read() {
            let printing = Printing::new(RUN);
            let data = measure(&System::default(), &printing.argv, 7).expect("a run");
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

    #[test]
    fn line_reader_bounds_oversized_single_chunk_and_handles_contiguous_lines_zero_copy() {
        let mut reader = LineReader::new(10, 8);
        let mut seen = Vec::new();
        reader.feed(b"abc\r\ndef\n", &mut |n, line| {
            seen.push((n, String::from_utf8_lossy(line).into_owned()));
        });
        assert_eq!(seen, [(1, "abc".to_string()), (2, "def".to_string())]);
        assert_eq!(
            reader.partial.capacity(),
            0,
            "contiguous complete lines should not allocate partial"
        );

        let mut oversized = LineReader::new(10, 8);
        let big = vec![b'x'; 1024];
        oversized.feed(&big, &mut |_, _| {
            panic!("oversized line must not be emitted")
        });
        assert_eq!(
            oversized.stopped(),
            Some(LineLimit::TooLong { line: 1, limit: 8 })
        );
        assert_eq!(
            oversized.partial.capacity(),
            0,
            "oversized single chunk must be rejected before extending partial"
        );

        let mut oversized_with_nl = LineReader::new(10, 8);
        let mut big_nl = vec![b'y'; 1024];
        big_nl.push(b'\n');
        oversized_with_nl.feed(&big_nl, &mut |_, _| {
            panic!("oversized line with newline must not be emitted")
        });
        assert_eq!(
            oversized_with_nl.stopped(),
            Some(LineLimit::TooLong { line: 1, limit: 8 })
        );
        assert_eq!(oversized_with_nl.partial.capacity(), 0);
    }

    #[test]
    fn linux_cpu_name_supports_x86_and_arm_cpuinfo() {
        assert_eq!(
            linux_cpu_name("processor : 0\nmodel name : AMD EPYC 9654\n").as_deref(),
            Some("AMD EPYC 9654")
        );
        assert_eq!(
            linux_cpu_name("Model : Raspberry Pi 5 Model B\n").as_deref(),
            Some("Raspberry Pi 5 Model B")
        );
        assert_eq!(
            linux_cpu_name("Hardware : BCM2835\n").as_deref(),
            Some("BCM2835")
        );
        assert_eq!(
            linux_cpu_name("CPU implementer : 0x41\nCPU part : 0xd0c\n").as_deref(),
            Some("arm-0x41-0xd0c")
        );
        assert_eq!(linux_cpu_name("flags : neon\n"), None);
    }
}
