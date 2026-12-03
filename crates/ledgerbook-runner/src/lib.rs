//! The runner of ledgerbook (ADR 0006, 0007, 0008). It runs every cell of a spec through the
//! [`Program`] port, reads the run each command prints, and records it through the [`RunStore`]
//! port. A run that fails is recorded too, with `passed` false, so a grid that fails is visible in
//! the store.
//!
//! When the spec names a service, the runner starts it, waits until it answers, runs the command
//! while it is up, and stops it: once per cell, or around every run. Dropping the service stops it,
//! so every way out of a cell stops it, including an error and an interruption.
//!
//! The spec sets the measurement, the group and the conditions. A run's output may add observations
//! and conditions; the spec's values win over the output's conditions, and an output may not use the
//! names of the runner's own observations.

// Every public item is documented: a product that depends on ledgerbook reads this API in rustdoc.
#![warn(missing_docs)]

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::thread;
use std::time::{Duration, Instant};

use ledgerbook::domain::{Conditions, Direction, Observation, RunData, RunId, Value};
use ledgerbook::error::RecordError;
use ledgerbook::store::{record, RunStore};
use ledgerbook_run::{command_line, read_run, Program, Service, ServiceState};
use ledgerbook_spec::{Cell, Lifetime, Spec, SpecError, VERSION};

/// The observation names the runner records itself.
const WALL_TIME: &str = "wall_time";
const PASSED: &str = "passed";
const PEAK_MEMORY: &str = "peak_memory";
const HTTP_FIRST_BYTE: &str = "http_first_byte";
const HTTP_TOTAL: &str = "http_total";
const SERVICE_READY: &str = "service_ready";
const BYTES_PER_MIB: f64 = 1_048_576.0;
const MS: &str = "ms";
const MIB: &str = "MiB";

/// An observation the runner records itself in a spec run, besides what the command prints. The
/// table [`RECORDED`] is what `ledgerbook schema` lists, and a test keeps it equal to what the
/// runner records, so it cannot drift.
pub struct Recorded {
    /// The observation's name.
    pub name: &'static str,
    /// `number` or `flag`.
    pub kind: &'static str,
    /// The unit of a number. Flags have none.
    pub unit: Option<&'static str>,
    /// `lower` for a number, whose smaller value is better, and `none` for a flag.
    pub better: &'static str,
    /// When the runner records it, for people.
    pub when: &'static str,
}

/// Every observation the runner records itself in a spec run.
pub const RECORDED: &[Recorded] = &[
    Recorded {
        name: WALL_TIME,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        when: "Whenever the command ran: the time from starting it until it ended.",
    },
    Recorded {
        name: PEAK_MEMORY,
        kind: "number",
        unit: Some(MIB),
        better: "lower",
        when: "Whenever the command ran: the largest resident memory it used.",
    },
    Recorded {
        name: PASSED,
        kind: "flag",
        unit: None,
        better: "none",
        when: "Always: true when the command exited 0 in time, printed a run, and the spec's http request, if any, answered 2xx.",
    },
    Recorded {
        name: SERVICE_READY,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        when: "When the spec's service has lifetime run: the time from starting the service until its ready URL answered 2xx.",
    },
    Recorded {
        name: HTTP_FIRST_BYTE,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        when: "When the spec has http and the run passed: the time from sending the request until the response headers arrived.",
    },
    Recorded {
        name: HTTP_TOTAL,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        when: "When the spec has http and the run passed: the time from sending the request until the whole body was read.",
    },
];

/// The longest a single readiness request may take, so an interruption is seen within seconds.
const READY_REQUEST_LIMIT: Duration = Duration::from_secs(2);

/// One recorded run, as the runner reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedRun {
    /// The identity the store gave the run.
    pub id: RunId,
    /// The cell's position in grid order, from 1.
    pub cell: usize,
    /// Whether the run passed.
    pub passed: bool,
}

#[derive(Debug)]
/// Why a spec could not be run to its end.
pub enum RunnerError {
    /// The spec cannot be run: its grid or its placeholders are wrong.
    Spec(SpecError),
    /// A command could not be started. The runs recorded before it stay recorded.
    NotStarted(io::Error),
    /// The service program could not be started, or its state could not be read.
    ServiceNotStarted(io::Error),
    /// A run could not be stored.
    Record(RecordError),
    /// The user interrupted. What was running was stopped; the runs recorded before stay.
    Interrupted,
}

impl fmt::Display for RunnerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spec(error) => write!(f, "{error}"),
            Self::NotStarted(error) => write!(
                f,
                "the command could not be started: {error}; the runs before it are recorded"
            ),
            Self::ServiceNotStarted(error) => write!(
                f,
                "the service could not be started: {error}; the runs before it are recorded"
            ),
            Self::Record(error) => write!(f, "{error}"),
            Self::Interrupted => write!(
                f,
                "interrupted; what was running is stopped and the runs before it are recorded"
            ),
        }
    }
}

impl std::error::Error for RunnerError {}

impl From<SpecError> for RunnerError {
    fn from(error: SpecError) -> Self {
        Self::Spec(error)
    }
}

/// The result of one GET request, with its two times (ADR 0007).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpReply {
    /// The HTTP status code.
    pub status: u16,
    /// From sending the request until the response headers have arrived.
    pub first_byte: Duration,
    /// From sending the request until the whole body has been read.
    pub total: Duration,
}

/// The port for an HTTP request, for the spec's `http` URL and its service's `ready` URL. The
/// adapter is `ledgerbook-http`; tests use a fake.
pub trait HttpClient {
    /// Requests `url` with a GET, for at most `limit`, and reads the whole body. An error means the
    /// request did not complete.
    fn get(&self, url: &str, limit: Duration) -> io::Result<HttpReply>;
}

/// A service that answered, still running, with the time it took to answer.
struct Up {
    /// Held, not read: dropping it stops the service.
    _service: Box<dyn Service>,
    ready_after: Duration,
}

/// What came of starting the service of a cell or a run.
enum Bring {
    NoService,
    Up(Up),
    /// It exited, or was not ready in time. The reason is for people.
    Down(String),
}

/// What one attempt at a command came to. A fact that was not measured is `None`.
struct Attempt {
    elapsed: Option<Duration>,
    /// The largest resident memory of the command, in bytes.
    peak_memory: Option<u64>,
    /// The time the service took to answer, when it was started for this run.
    service_ready: Option<Duration>,
    /// The request's times, when the spec names a URL and the request passed.
    http: Option<HttpReply>,
    /// The run the command printed, when it passed; otherwise the reason it did not.
    outcome: Result<RunData, String>,
}

impl Attempt {
    /// A run whose command never ran, because its service did not come up.
    fn not_run(reason: String) -> Attempt {
        Attempt {
            elapsed: None,
            peak_memory: None,
            service_ready: None,
            http: None,
            outcome: Err(reason),
        }
    }
}

/// Runs specs. The caller provides the ports, the clock, the conditions every run has (such as the
/// operating system), and the spec's identity.
pub struct Runner<'a> {
    /// How programs and services are started.
    pub program: &'a dyn Program,
    /// The time in milliseconds since 1970, for each run.
    pub clock: &'a dyn Fn() -> i64,
    /// The conditions of the machine, as `machine_conditions` of `ledgerbook-run` gives them.
    pub machine: Conditions,
    /// The SHA-256 of the spec's bytes, recorded with each run.
    pub spec_sha256: String,
    /// How a URL is requested.
    pub http: &'a dyn HttpClient,
    /// How long to wait between two readiness requests.
    pub poll: Duration,
    /// Whether the user interrupted. Checked between attempts and while a service starts.
    pub interrupted: &'a dyn Fn() -> bool,
}

impl Runner<'_> {
    /// Runs every cell of the spec: its warm-up runs (not recorded), then its recorded runs, cell by
    /// cell in grid order. Each recorded run is stored as soon as it finishes. `progress` gets one
    /// line per run.
    pub fn run(
        &self,
        spec: &Spec,
        store: &mut dyn RunStore,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Vec<RecordedRun>, RunnerError> {
        let cells = spec.cells()?;
        let total = cells.len();
        let mut recorded = Vec::new();
        for (index, cell) in cells.iter().enumerate() {
            let position = index + 1;
            let argv = to_os(spec.command_for(cell)?);
            // With a cell lifetime the service is up for the whole cell. It is stopped when this
            // value is dropped: at the end of the cell, or on any error.
            let shared = match spec.service.as_ref().map(|service| service.lifetime) {
                Some(Lifetime::Cell) => Some(self.bring_up(spec, cell)?),
                _ => None,
            };
            for warmup in 1..=spec.warmup {
                self.go(spec, cell, &argv, shared.as_ref())?;
                progress(&format!(
                    "cell {position}/{total} warm-up {warmup}/{}",
                    spec.warmup
                ));
            }
            for repetition in 1..=spec.repeat {
                let attempt = self.go(spec, cell, &argv, shared.as_ref())?;
                let reason = attempt.outcome.as_ref().err().cloned();
                let passed = reason.is_none();
                let data = self.run_data(spec, cell, &argv, attempt)?;
                let id = record(store, data).map_err(RunnerError::Record)?;
                progress(&format!(
                    "cell {position}/{total} run {repetition}/{}: {} recorded as {}",
                    spec.repeat,
                    match &reason {
                        None => "passed".to_string(),
                        Some(reason) => format!("not passed ({reason})"),
                    },
                    id.0
                ));
                recorded.push(RecordedRun {
                    id,
                    cell: position,
                    passed,
                });
            }
        }
        Ok(recorded)
    }

    /// One attempt. With a run lifetime the service is started before it and stopped after it.
    fn go(
        &self,
        spec: &Spec,
        cell: &Cell,
        argv: &[OsString],
        shared: Option<&Bring>,
    ) -> Result<Attempt, RunnerError> {
        if (self.interrupted)() {
            return Err(RunnerError::Interrupted);
        }
        match shared {
            Some(Bring::Down(reason)) => return Ok(Attempt::not_run(reason.clone())),
            Some(_) => return self.attempt(spec, argv, None),
            None => {}
        }
        match self.bring_up(spec, cell)? {
            Bring::NoService => self.attempt(spec, argv, None),
            Bring::Down(reason) => Ok(Attempt::not_run(reason)),
            Bring::Up(up) => {
                let attempt = self.attempt(spec, argv, Some(up.ready_after));
                drop(up);
                attempt
            }
        }
    }

    /// Starts the spec's service for the cell and waits until its `ready` URL answers 2xx.
    fn bring_up(&self, spec: &Spec, cell: &Cell) -> Result<Bring, RunnerError> {
        let (Some(service), Some(command)) = (&spec.service, spec.service_command_for(cell)?)
        else {
            return Ok(Bring::NoService);
        };
        let argv = to_os(command);
        let started = Instant::now();
        let mut running = self
            .program
            .start_service(&argv)
            .map_err(RunnerError::ServiceNotStarted)?;
        loop {
            if (self.interrupted)() {
                return Err(RunnerError::Interrupted);
            }
            match running.state().map_err(RunnerError::ServiceNotStarted)? {
                ServiceState::Exited(code) => {
                    return Ok(Bring::Down(match code {
                        Some(code) => {
                            format!("the service exited with code {code} before it was ready")
                        }
                        None => "the service was killed before it was ready".to_string(),
                    }));
                }
                ServiceState::Running => {}
            }
            let elapsed = started.elapsed();
            if elapsed >= service.ready_timeout {
                return Ok(Bring::Down(format!(
                    "the service was not ready after {}",
                    describe_timeout(service.ready_timeout)
                )));
            }
            let limit = (service.ready_timeout - elapsed).min(READY_REQUEST_LIMIT);
            if let Ok(reply) = self.http.get(&service.ready, limit) {
                if (200..300).contains(&reply.status) {
                    return Ok(Bring::Up(Up {
                        _service: running,
                        ready_after: started.elapsed(),
                    }));
                }
            }
            thread::sleep(self.poll);
        }
    }

    fn attempt(
        &self,
        spec: &Spec,
        argv: &[OsString],
        service_ready: Option<Duration>,
    ) -> Result<Attempt, RunnerError> {
        let execution =
            self.program
                .execute(argv, Some(spec.timeout))
                .map_err(|error| match error.kind() {
                    io::ErrorKind::Interrupted => RunnerError::Interrupted,
                    _ => RunnerError::NotStarted(error),
                })?;
        let outcome = if execution.timed_out {
            Err(format!(
                "stopped after its time limit of {}",
                describe_timeout(spec.timeout)
            ))
        } else if let Some(code) = execution.code.filter(|code| *code != 0) {
            Err(format!("exit code {code}"))
        } else if execution.code.is_none() {
            Err("killed by a signal".to_string())
        } else {
            read_run(&execution.stdout, 0)
                .map_err(|error| format!("its output is not a run: {error}"))
                .and_then(
                    |data| match data.observations.iter().find(|o| is_runner_name(&o.name)) {
                        Some(clash) => Err(format!(
                            "its output uses the name '{}', which the runner records",
                            clash.name
                        )),
                        None => Ok(data),
                    },
                )
        };
        let (outcome, http) = match (outcome, &spec.http) {
            (Ok(output), Some(url)) => match self.http.get(url, spec.timeout) {
                Ok(reply) if (200..300).contains(&reply.status) => (Ok(output), Some(reply)),
                Ok(reply) => (Err(format!("HTTP status {}", reply.status)), None),
                Err(error) => (Err(format!("the HTTP request failed: {error}")), None),
            },
            (outcome, _) => (outcome, None),
        };
        Ok(Attempt {
            elapsed: Some(execution.elapsed),
            peak_memory: Some(execution.peak_memory),
            service_ready,
            http,
            outcome,
        })
    }

    fn run_data(
        &self,
        spec: &Spec,
        cell: &Cell,
        argv: &[OsString],
        attempt: Attempt,
    ) -> Result<RunData, RunnerError> {
        let passed = attempt.outcome.is_ok();
        let mut conditions = Conditions::new();
        let mut observations = Vec::new();
        if let Ok(output) = attempt.outcome {
            conditions.extend(output.conditions);
            observations.extend(output.observations);
        }
        conditions.extend(self.machine.clone());
        conditions.extend(spec.conditions_for(cell));
        conditions.insert("command".to_string(), command_line(argv));
        if let Some(service) = spec.service_command_for(cell)? {
            conditions.insert("service".to_string(), command_line(&to_os(service)));
        }
        conditions.insert("spec_sha256".to_string(), self.spec_sha256.clone());
        conditions.insert("spec_version".to_string(), VERSION.to_string());
        if let Some(elapsed) = attempt.elapsed {
            observations.push(number(WALL_TIME, elapsed.as_secs_f64() * 1000.0, MS));
        }
        observations.push(Observation {
            name: PASSED.to_string(),
            value: Value::Flag(passed),
        });
        if let Some(bytes) = attempt.peak_memory {
            observations.push(number(PEAK_MEMORY, bytes as f64 / BYTES_PER_MIB, MIB));
        }
        if let Some(ready) = attempt.service_ready {
            observations.push(number(SERVICE_READY, ready.as_secs_f64() * 1000.0, MS));
        }
        if let Some(reply) = attempt.http {
            observations.push(number(
                HTTP_FIRST_BYTE,
                reply.first_byte.as_secs_f64() * 1000.0,
                MS,
            ));
            observations.push(number(HTTP_TOTAL, reply.total.as_secs_f64() * 1000.0, MS));
        }
        Ok(RunData {
            measurement: spec.measurement.clone(),
            group: spec.group_for(cell)?,
            recorded_at_ms: (self.clock)(),
            conditions,
            observations,
            raw: None,
        })
    }
}

fn to_os(words: Vec<String>) -> Vec<OsString> {
    words.into_iter().map(OsString::from).collect()
}

/// A number observation the runner records, where lower is better.
fn number(name: &str, value: f64, unit: &str) -> Observation {
    Observation {
        name: name.to_string(),
        value: Value::Number {
            value,
            unit: unit.to_string(),
            better: Direction::LowerIsBetter,
        },
    }
}

fn is_runner_name(name: &str) -> bool {
    RECORDED.iter().any(|recorded| recorded.name == name)
}

fn describe_timeout(limit: Duration) -> String {
    let millis = limit.as_millis();
    if millis.is_multiple_of(3_600_000) {
        format!("{} h", millis / 3_600_000)
    } else if millis.is_multiple_of(60_000) {
        format!("{} min", millis / 60_000)
    } else if millis.is_multiple_of(1000) {
        format!("{} s", millis / 1000)
    } else {
        format!("{millis} ms")
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell as StdCell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;

    use ledgerbook::store::{Filter, RunStore};
    use ledgerbook_run::Execution;
    use ledgerbook_testkit::InMemoryStore;

    use super::*;

    /// A program that answers from a script, one reply per start, and records what it was asked.
    enum Reply {
        Finished {
            stdout: &'static str,
            code: Option<i32>,
            timed_out: bool,
        },
        NotStarted,
        Interrupted,
    }

    /// What starting a service does, one per start.
    #[derive(Clone, Copy)]
    enum Svc {
        Up,
        /// It has already exited with this code when it is first asked.
        Exits(Option<i32>),
        CannotStart,
    }

    /// A service that logs its own stop, so the order of starts, runs and stops can be checked.
    struct FakeService {
        exit: Option<Option<i32>>,
        events: Rc<RefCell<Vec<String>>>,
    }

    impl Service for FakeService {
        fn state(&mut self) -> io::Result<ServiceState> {
            Ok(match self.exit {
                Some(code) => ServiceState::Exited(code),
                None => ServiceState::Running,
            })
        }
    }

    impl Drop for FakeService {
        fn drop(&mut self) {
            self.events.borrow_mut().push("stop".to_string());
        }
    }

    #[derive(Default)]
    struct Scripted {
        replies: RefCell<VecDeque<Reply>>,
        calls: RefCell<Vec<(Vec<String>, Option<Duration>)>>,
        services: RefCell<VecDeque<Svc>>,
        /// "start <command>", "run" and "stop", in the order they happened.
        events: Rc<RefCell<Vec<String>>>,
    }

    impl Scripted {
        fn with(replies: Vec<Reply>) -> Self {
            Scripted {
                replies: RefCell::new(replies.into()),
                ..Scripted::default()
            }
        }

        fn with_services(self, services: Vec<Svc>) -> Self {
            *self.services.borrow_mut() = services.into();
            self
        }

        fn events(&self) -> Vec<String> {
            self.events.borrow().clone()
        }
    }

    impl Program for Scripted {
        fn execute(&self, argv: &[OsString], limit: Option<Duration>) -> io::Result<Execution> {
            let words = argv
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            self.calls.borrow_mut().push((words, limit));
            self.events.borrow_mut().push("run".to_string());
            match self.replies.borrow_mut().pop_front() {
                Some(Reply::Finished {
                    stdout,
                    code,
                    timed_out,
                }) => Ok(Execution {
                    stdout: stdout.as_bytes().to_vec(),
                    code,
                    elapsed: Duration::from_millis(250),
                    peak_memory: 2 * 1_048_576,
                    timed_out,
                }),
                Some(Reply::NotStarted) => Err(io::Error::from(io::ErrorKind::NotFound)),
                Some(Reply::Interrupted) => Err(io::Error::from(io::ErrorKind::Interrupted)),
                None => panic!("the program was started more often than scripted"),
            }
        }

        fn start_service(&self, argv: &[OsString]) -> io::Result<Box<dyn Service>> {
            let words: Vec<String> = argv
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            let behaviour = self.services.borrow_mut().pop_front().unwrap_or(Svc::Up);
            if let Svc::CannotStart = behaviour {
                return Err(io::Error::from(io::ErrorKind::NotFound));
            }
            self.events
                .borrow_mut()
                .push(format!("start {}", words.join(" ")));
            Ok(Box::new(FakeService {
                exit: match behaviour {
                    Svc::Exits(code) => Some(code),
                    _ => None,
                },
                events: self.events.clone(),
            }))
        }
    }

    const OUTPUT: &str = r#"{"measurement":"x","conditions":{"engine":"llama"},"observations":[{"name":"prompt_ms","kind":"number","value":8944,"unit":"ms","better":"lower"}]}"#;

    fn ok(stdout: &'static str) -> Reply {
        Reply::Finished {
            stdout,
            code: Some(0),
            timed_out: false,
        }
    }

    fn spec(extra: &str) -> Spec {
        Spec::parse(&format!(
            "spec = 1\nmeasurement = \"cold-load\"\ncommand = [\"bench\", \"{{model}}\"]\ntimeout = \"10m\"\nrepeat = 2\nwarmup = 1\nconditions = {{ cache = \"cold\" }}\n{extra}\n[grid]\nmodel = [\"a\", \"b\"]\n"
        ))
        .expect("a valid spec")
    }

    /// An HTTP port that must not be asked: for specs without a URL, and for commands that fail.
    struct NoHttp;

    impl HttpClient for NoHttp {
        fn get(&self, url: &str, _: Duration) -> io::Result<HttpReply> {
            panic!("no request was expected, got one for {url}")
        }
    }

    /// An HTTP port that answers with one status and fixed times.
    struct FixedHttp(u16);

    impl HttpClient for FixedHttp {
        fn get(&self, _: &str, _: Duration) -> io::Result<HttpReply> {
            Ok(HttpReply {
                status: self.0,
                first_byte: Duration::from_millis(3),
                total: Duration::from_millis(5),
            })
        }
    }

    fn runner_with<'a>(program: &'a dyn Program, http: &'a dyn HttpClient) -> Runner<'a> {
        Runner {
            program,
            clock: &|| 1_000,
            machine: [("os".to_string(), "test".to_string())]
                .into_iter()
                .collect(),
            spec_sha256: "abc123".to_string(),
            http,
            poll: Duration::ZERO,
            interrupted: &|| false,
        }
    }

    fn runner(program: &dyn Program) -> Runner<'_> {
        runner_with(program, &NoHttp)
    }

    fn run_all(
        spec: &Spec,
        program: &dyn Program,
        store: &mut InMemoryStore,
    ) -> Result<Vec<RecordedRun>, RunnerError> {
        runner(program).run(spec, store, &mut |_| {})
    }

    #[test]
    fn each_cell_runs_its_warmup_then_its_repeats_and_only_the_repeats_are_recorded() {
        let program = Scripted::with(vec![
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
        ]);
        let mut store = InMemoryStore::default();
        let recorded = run_all(&spec(""), &program, &mut store).unwrap();
        assert_eq!(program.calls.borrow().len(), 6);
        assert_eq!(recorded.len(), 4);
        assert_eq!(store.list(&Filter::default()).unwrap().len(), 4);
        assert!(recorded.iter().all(|run| run.passed));
        assert_eq!(
            recorded.iter().map(|run| run.cell).collect::<Vec<_>>(),
            [1, 1, 2, 2]
        );
    }

    #[test]
    fn the_time_limit_is_passed_to_every_start() {
        let program = Scripted::with(vec![
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
        ]);
        run_all(&spec(""), &program, &mut InMemoryStore::default()).unwrap();
        assert!(program
            .calls
            .borrow()
            .iter()
            .all(|(_, limit)| *limit == Some(Duration::from_secs(600))));
    }

    #[test]
    fn a_run_keeps_the_output_observations_and_adds_its_own() {
        let program = Scripted::with(vec![
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
        ]);
        let mut store = InMemoryStore::default();
        run_all(&spec(""), &program, &mut store).unwrap();
        let run = store.get(RunId(1)).unwrap();
        let names: Vec<&str> = run
            .data
            .observations
            .iter()
            .map(|o| o.name.as_str())
            .collect();
        assert_eq!(names, ["prompt_ms", "wall_time", "passed", "peak_memory"]);
        assert_eq!(
            run.data.observations[3].value,
            Value::Number {
                value: 2.0,
                unit: "MiB".into(),
                better: Direction::LowerIsBetter,
            }
        );
        assert_eq!(run.data.observations[2].value, Value::Flag(true));
        assert_eq!(
            run.data.observations[1].value,
            Value::Number {
                value: 250.0,
                unit: "ms".into(),
                better: Direction::LowerIsBetter,
            }
        );
    }

    #[test]
    fn a_failed_run_is_recorded_as_not_passed_with_its_time() {
        let program = Scripted::with(vec![
            ok(OUTPUT),
            Reply::Finished {
                stdout: "",
                code: Some(3),
                timed_out: false,
            },
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
        ]);
        let mut store = InMemoryStore::default();
        let recorded = run_all(&spec(""), &program, &mut store).unwrap();
        assert!(!recorded[0].passed);
        let run = store.get(recorded[0].id).unwrap();
        let names: Vec<&str> = run
            .data
            .observations
            .iter()
            .map(|o| o.name.as_str())
            .collect();
        assert_eq!(names, ["wall_time", "passed", "peak_memory"]);
        assert_eq!(run.data.observations[1].value, Value::Flag(false));
    }

    #[test]
    fn a_run_stopped_at_its_time_limit_is_a_failure() {
        let program = Scripted::with(vec![
            ok(OUTPUT),
            Reply::Finished {
                stdout: "",
                code: None,
                timed_out: true,
            },
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
        ]);
        let recorded = run_all(&spec(""), &program, &mut InMemoryStore::default()).unwrap();
        assert!(!recorded[0].passed);
    }

    #[test]
    fn output_that_is_not_a_run_is_a_failure_and_says_so_on_progress() {
        let program = Scripted::with(vec![
            ok(OUTPUT),
            ok("took 8944 ms"),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
        ]);
        let mut messages = Vec::new();
        let mut store = InMemoryStore::default();
        let recorded = runner(&program)
            .run(&spec(""), &mut store, &mut |line| {
                messages.push(line.to_string())
            })
            .unwrap();
        assert!(!recorded[0].passed);
        assert_eq!(messages.len(), 6);
        assert!(messages[1].contains("not passed"), "{messages:?}");
    }

    #[test]
    fn output_that_uses_a_runner_name_is_a_failure() {
        let clash =
            r#"{"measurement":"x","observations":[{"name":"passed","kind":"flag","value":true}]}"#;
        let program = Scripted::with(vec![
            ok(OUTPUT),
            ok(clash),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
        ]);
        let recorded = run_all(&spec(""), &program, &mut InMemoryStore::default()).unwrap();
        assert!(!recorded[0].passed);
    }

    #[test]
    fn spec_settings_and_identity_are_recorded_with_each_run() {
        let program = Scripted::with(vec![
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
        ]);
        let mut store = InMemoryStore::default();
        let recorded = run_all(&spec("group = \"{model}\""), &program, &mut store).unwrap();
        let run = store.get(recorded[2].id).unwrap();
        assert_eq!(run.data.measurement, "cold-load");
        assert_eq!(run.data.group.as_deref(), Some("b"));
        assert_eq!(run.data.recorded_at_ms, 1_000);
        let conditions = &run.data.conditions;
        assert_eq!(conditions.get("cache").map(String::as_str), Some("cold"));
        assert_eq!(conditions.get("model").map(String::as_str), Some("b"));
        assert_eq!(conditions.get("engine").map(String::as_str), Some("llama"));
        assert_eq!(conditions.get("os").map(String::as_str), Some("test"));
        assert_eq!(
            conditions.get("spec_sha256").map(String::as_str),
            Some("abc123")
        );
        assert_eq!(
            conditions.get("spec_version").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            conditions.get("command").map(String::as_str),
            Some("bench b")
        );
    }

    #[test]
    fn a_command_that_cannot_start_stops_the_spec_and_keeps_the_runs_before_it() {
        // Cell 1: warm-up and two runs. Cell 2: its warm-up cannot start.
        let program = Scripted::with(vec![ok(OUTPUT), ok(OUTPUT), ok(OUTPUT), Reply::NotStarted]);
        let mut store = InMemoryStore::default();
        let error = run_all(&spec(""), &program, &mut store).unwrap_err();
        assert!(matches!(error, RunnerError::NotStarted(_)), "{error:?}");
        assert_eq!(store.list(&Filter::default()).unwrap().len(), 2);
    }

    #[test]
    fn a_group_that_is_not_a_name_is_refused_before_anything_runs() {
        let program = Scripted::default();
        let bad = spec("group = \"{model} x\"");
        let error = run_all(&bad, &program, &mut InMemoryStore::default()).unwrap_err();
        assert!(matches!(error, RunnerError::Spec(_)), "{error:?}");
        assert!(program.calls.borrow().is_empty());
    }

    #[test]
    fn the_time_limit_is_described_in_its_own_unit() {
        assert_eq!(describe_timeout(Duration::from_secs(600)), "10 min");
        assert_eq!(describe_timeout(Duration::from_secs(7200)), "2 h");
        assert_eq!(describe_timeout(Duration::from_millis(1500)), "1500 ms");
    }

    fn http_spec() -> Spec {
        spec("http = \"http://example.test/ready\"")
    }

    #[test]
    fn a_passing_run_with_a_url_records_the_request_times() {
        let program = Scripted::with(vec![
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
        ]);
        let mut store = InMemoryStore::default();
        let http = FixedHttp(200);
        let recorded = runner_with(&program, &http)
            .run(&http_spec(), &mut store, &mut |_| {})
            .unwrap();
        assert!(recorded.iter().all(|run| run.passed));
        let run = store.get(recorded[0].id).unwrap();
        let names: Vec<&str> = run
            .data
            .observations
            .iter()
            .map(|o| o.name.as_str())
            .collect();
        assert!(
            names.contains(&"http_first_byte") && names.contains(&"http_total"),
            "{names:?}"
        );
    }

    #[test]
    fn a_status_outside_2xx_is_not_a_pass() {
        let program = Scripted::with(vec![
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
        ]);
        let mut store = InMemoryStore::default();
        let http = FixedHttp(500);
        let recorded = runner_with(&program, &http)
            .run(&http_spec(), &mut store, &mut |_| {})
            .unwrap();
        assert!(recorded.iter().all(|run| !run.passed));
        let run = store.get(recorded[0].id).unwrap();
        assert!(run.data.observations.iter().all(|o| o.name != "http_total"));
    }

    #[test]
    fn a_request_is_made_only_after_a_command_that_passes() {
        struct Counting(std::cell::Cell<u32>);
        impl HttpClient for Counting {
            fn get(&self, _: &str, _: Duration) -> io::Result<HttpReply> {
                self.0.set(self.0.get() + 1);
                Ok(HttpReply {
                    status: 200,
                    first_byte: Duration::from_millis(1),
                    total: Duration::from_millis(2),
                })
            }
        }
        // Six attempts: each of the two cells has one warm-up and two runs. The second fails.
        let program = Scripted::with(vec![
            ok(OUTPUT),
            Reply::Finished {
                stdout: "",
                code: Some(3),
                timed_out: false,
            },
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
        ]);
        let http = Counting(std::cell::Cell::new(0));
        let mut store = InMemoryStore::default();
        runner_with(&program, &http)
            .run(&http_spec(), &mut store, &mut |_| {})
            .unwrap();
        assert_eq!(http.0.get(), 5, "five attempts passed, so five requests");
    }

    // ---- services (ADR 0008) ----

    const SERVICE: &str = "[service]\ncommand = [\"srv\", \"{model}\"]\nready = \"http://example.test/health\"\nready_timeout = \"5m\"\n";

    fn spec_with_service(lifetime: &str) -> Spec {
        spec(&format!("{SERVICE}lifetime = \"{lifetime}\"\n"))
    }

    fn six_ok() -> Vec<Reply> {
        (0..6).map(|_| ok(OUTPUT)).collect()
    }

    /// An HTTP port that never answers.
    struct NeverReady;

    impl HttpClient for NeverReady {
        fn get(&self, _: &str, _: Duration) -> io::Result<HttpReply> {
            Err(io::Error::from(io::ErrorKind::ConnectionRefused))
        }
    }

    /// An HTTP port that refuses the first `n` requests and then answers 200.
    struct ReadyAfter(StdCell<u32>);

    impl HttpClient for ReadyAfter {
        fn get(&self, _: &str, _: Duration) -> io::Result<HttpReply> {
            if self.0.get() > 0 {
                self.0.set(self.0.get() - 1);
                return Err(io::Error::from(io::ErrorKind::ConnectionRefused));
            }
            Ok(HttpReply {
                status: 200,
                first_byte: Duration::from_millis(1),
                total: Duration::from_millis(1),
            })
        }
    }

    fn run_with_http(
        spec: &Spec,
        program: &Scripted,
        http: &dyn HttpClient,
        store: &mut InMemoryStore,
    ) -> Result<Vec<RecordedRun>, RunnerError> {
        runner_with(program, http).run(spec, store, &mut |_| {})
    }

    fn names(store: &InMemoryStore, id: RunId) -> Vec<String> {
        let run = store.get(id).unwrap();
        run.data
            .observations
            .iter()
            .map(|o| o.name.clone())
            .collect()
    }

    #[test]
    fn a_cell_lifetime_starts_one_service_per_cell_and_stops_it_after_the_cell() {
        let program = Scripted::with(six_ok());
        let mut store = InMemoryStore::default();
        run_with_http(
            &spec_with_service("cell"),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap();
        assert_eq!(
            program.events(),
            [
                "start srv a",
                "run",
                "run",
                "run",
                "stop",
                "start srv b",
                "run",
                "run",
                "run",
                "stop",
            ]
        );
    }

    #[test]
    fn a_run_lifetime_starts_and_stops_a_service_around_every_run() {
        let program = Scripted::with(six_ok());
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(
            &spec_with_service("run"),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap();
        let events = program.events();
        assert_eq!(events.len(), 18, "{events:?}");
        for attempt in events.chunks(3) {
            assert!(
                attempt[0].starts_with("start srv ") && attempt[1] == "run" && attempt[2] == "stop",
                "{events:?}"
            );
        }
        assert!(names(&store, recorded[0].id).contains(&"service_ready".to_string()));
    }

    #[test]
    fn a_cell_service_has_no_ready_time_because_its_start_belongs_to_no_run() {
        let program = Scripted::with(six_ok());
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(
            &spec_with_service("cell"),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap();
        assert!(!names(&store, recorded[0].id).contains(&"service_ready".to_string()));
    }

    #[test]
    fn the_service_command_is_a_condition_of_the_run() {
        let program = Scripted::with(six_ok());
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(
            &spec_with_service("cell"),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap();
        let run = store.get(recorded[2].id).unwrap();
        assert_eq!(
            run.data.conditions.get("service").map(String::as_str),
            Some("srv b")
        );
    }

    #[test]
    fn the_runner_waits_until_the_ready_url_answers() {
        let program = Scripted::with(six_ok());
        let http = ReadyAfter(StdCell::new(3));
        let mut store = InMemoryStore::default();
        let recorded =
            run_with_http(&spec_with_service("cell"), &program, &http, &mut store).unwrap();
        assert!(recorded.iter().all(|run| run.passed));
    }

    #[test]
    fn a_service_that_is_never_ready_makes_not_passed_runs_without_running_the_command() {
        let program = Scripted::default();
        let text = format!("{SERVICE}lifetime = \"cell\"\n").replace("5m", "1ms");
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(&spec(&text), &program, &NeverReady, &mut store).unwrap();
        assert_eq!(recorded.len(), 4);
        assert!(recorded.iter().all(|run| !run.passed));
        assert!(
            !program.events().contains(&"run".to_string()),
            "{:?}",
            program.events()
        );
        assert_eq!(names(&store, recorded[0].id), ["passed"]);
        // The service of each cell was started and stopped, and the spec went on to the next cell.
        assert_eq!(
            program.events(),
            ["start srv a", "stop", "start srv b", "stop"]
        );
    }

    #[test]
    fn a_service_that_exits_before_it_is_ready_makes_not_passed_runs_with_the_reason() {
        let program = Scripted::default().with_services(vec![Svc::Exits(Some(3)), Svc::Up]);
        let mut messages = Vec::new();
        let mut store = InMemoryStore::default();
        let program = Scripted {
            replies: RefCell::new(vec![ok(OUTPUT), ok(OUTPUT), ok(OUTPUT)].into()),
            ..program
        };
        let recorded = runner_with(&program, &FixedHttp(200))
            .run(&spec_with_service("cell"), &mut store, &mut |line| {
                messages.push(line.to_string())
            })
            .unwrap();
        assert!(recorded[..2].iter().all(|run| !run.passed));
        assert!(
            recorded[2..].iter().all(|run| run.passed),
            "the next cell has its own service"
        );
        assert!(
            messages.iter().any(|m| m.contains("exited with code 3")),
            "{messages:?}"
        );
    }

    #[test]
    fn a_service_program_that_cannot_start_stops_the_spec_and_keeps_the_runs_before_it() {
        let program = Scripted::with(six_ok()).with_services(vec![Svc::Up, Svc::CannotStart]);
        let mut store = InMemoryStore::default();
        let error = run_with_http(
            &spec_with_service("cell"),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap_err();
        assert!(
            matches!(error, RunnerError::ServiceNotStarted(_)),
            "{error:?}"
        );
        assert_eq!(store.list(&Filter::default()).unwrap().len(), 2);
        assert_eq!(program.events().last().map(String::as_str), Some("stop"));
    }

    #[test]
    fn the_service_is_stopped_when_the_command_cannot_start() {
        let program = Scripted::with(vec![Reply::NotStarted]);
        let mut store = InMemoryStore::default();
        let error = run_with_http(
            &spec_with_service("cell"),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap_err();
        assert!(matches!(error, RunnerError::NotStarted(_)), "{error:?}");
        assert_eq!(program.events(), ["start srv a", "run", "stop"]);
    }

    #[test]
    fn an_interruption_while_the_command_runs_stops_the_service_and_returns() {
        let program = Scripted::with(vec![ok(OUTPUT), Reply::Interrupted]);
        let mut store = InMemoryStore::default();
        let error = run_with_http(
            &spec_with_service("cell"),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap_err();
        assert!(matches!(error, RunnerError::Interrupted), "{error:?}");
        assert_eq!(program.events().last().map(String::as_str), Some("stop"));
    }

    #[test]
    fn an_interruption_while_the_service_starts_stops_it() {
        let program = Scripted::default();
        let mut runner = runner_with(&program, &NeverReady);
        runner.interrupted = &|| true;
        let mut store = InMemoryStore::default();
        let error = runner
            .run(&spec_with_service("cell"), &mut store, &mut |_| {})
            .unwrap_err();
        assert!(matches!(error, RunnerError::Interrupted), "{error:?}");
        assert_eq!(program.events(), ["start srv a", "stop"]);
    }

    #[test]
    fn an_interruption_before_an_attempt_runs_nothing() {
        let program = Scripted::default();
        let mut runner = runner(&program);
        runner.interrupted = &|| true;
        let mut store = InMemoryStore::default();
        let error = runner.run(&spec(""), &mut store, &mut |_| {}).unwrap_err();
        assert!(matches!(error, RunnerError::Interrupted), "{error:?}");
        assert!(program.calls.borrow().is_empty());
    }

    #[test]
    fn the_table_of_recorded_observations_equals_what_a_full_run_records() {
        // A run with a service of run lifetime and an http request records every observation.
        let text = format!("http = \"http://example.test/ready\"\n{SERVICE}lifetime = \"run\"\n");
        let program = Scripted::with(six_ok());
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(&spec(&text), &program, &FixedHttp(200), &mut store).unwrap();
        let run = store.get(recorded[0].id).unwrap();
        // What the command printed is not the runner's.
        let own: Vec<&Observation> = run
            .data
            .observations
            .iter()
            .filter(|o| o.name != "prompt_ms")
            .collect();
        let mut recorded_names: Vec<&str> = own.iter().map(|o| o.name.as_str()).collect();
        let mut listed: Vec<&str> = RECORDED.iter().map(|r| r.name).collect();
        recorded_names.sort_unstable();
        listed.sort_unstable();
        assert_eq!(recorded_names, listed, "the table and the runner disagree");
        for observation in own {
            let entry = RECORDED
                .iter()
                .find(|r| r.name == observation.name)
                .unwrap();
            match &observation.value {
                Value::Number { unit, better, .. } => {
                    assert_eq!(entry.kind, "number", "{}", entry.name);
                    assert_eq!(entry.unit, Some(unit.as_str()), "{}", entry.name);
                    assert_eq!(*better, Direction::LowerIsBetter);
                    assert_eq!(entry.better, "lower");
                }
                Value::Flag(_) => {
                    assert_eq!(
                        (entry.kind, entry.unit, entry.better),
                        ("flag", None, "none")
                    );
                }
                other => panic!("{} is {other:?}", entry.name),
            }
        }
    }

    #[test]
    fn every_listed_observation_has_a_unique_name_and_a_description() {
        let mut names: Vec<&str> = RECORDED.iter().map(|r| r.name).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before);
        assert!(RECORDED.iter().all(|r| !r.when.is_empty()));
    }
}
