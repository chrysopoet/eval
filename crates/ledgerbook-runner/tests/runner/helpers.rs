use std::cell::Cell as StdCell;
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ledgerbook::domain::{Direction, Observation, RunId, Value};
use ledgerbook_runner::{
    CopiesRule, HttpClient, HttpReply, RecordedRun, Request, Runner, RunnerError, RECORDED,
};
use ledgerbook_spec::Spec;
use ledgerbook_testkit::InMemoryStore;
use sequester::{Execution, Program, Reading, Service, ServiceState, Start, Stopped};

/// A program that answers from a script, one reply per start, and records what it was asked.
#[derive(Clone)]
pub(crate) enum Reply {
    Finished {
        stdout: &'static str,
        code: Option<i32>,
        timed_out: bool,
    },
    /// Exits 0 after this many milliseconds, printing this.
    Took {
        stdout: String,
        millis: u64,
    },
    NotStarted,
    Interrupted,
}

/// What starting a service does, one per start.
#[derive(Clone, Copy)]
pub(crate) enum Svc {
    Up,
    /// It runs and produces the given stderr tail.
    UpWithTail(&'static [u8]),
    /// It has already exited with this code when it is first asked.
    Exits(Option<i32>),
    /// It has already exited with this code and the given stderr tail.
    ExitsWithTail {
        code: Option<i32>,
        tail: &'static [u8],
    },
    /// It stays running for `after` state checks, then reports exited with `code`.
    ExitsAfter {
        after: usize,
        code: Option<i32>,
    },
    CannotStart,
    /// It runs, but its memory cannot be read when it stops.
    Unreadable,
    /// It runs, and gives no footprint when it stops, as on a system other than macOS.
    NoFootprint,
    /// It runs, and gives no peak memory when it stops, as when the system no longer gives it.
    NoPeakMemory,
}

/// The peak memory every fake service reports when it is stopped: 3 MiB.
pub(crate) const SERVICE_BYTES: u64 = 3 * 1_048_576;

/// The peak footprint a fake service reports when it is stopped, unless it gives none: 5 MiB.
pub(crate) const FOOTPRINT_BYTES: u64 = 5 * 1_048_576;

/// A service that logs its own stop, so the order of starts, runs and stops can be checked.
pub(crate) struct FakeService {
    pub(crate) exit: Option<Option<i32>>,
    pub(crate) exit_after: Option<(usize, Option<i32>)>,
    pub(crate) state_checks: usize,
    pub(crate) events: Arc<Mutex<Vec<String>>>,
    pub(crate) stopped: bool,
    /// Its memory cannot be read when it is stopped.
    pub(crate) unreadable: bool,
    /// Its footprint, as the port gives it.
    pub(crate) footprint: Option<u64>,
    /// Its peak memory, as the port gives it.
    pub(crate) peak_memory: Option<u64>,
    /// Bounded stderr output captured for diagnostics.
    pub(crate) stderr_tail: Vec<u8>,
}

impl Service for FakeService {
    fn state(&mut self) -> Result<ServiceState, sequester::Error> {
        self.state_checks += 1;
        if let Some((after, code)) = self.exit_after {
            if self.state_checks > after {
                return Ok(ServiceState::Exited(code));
            }
        }
        Ok(match self.exit {
            Some(code) => ServiceState::Exited(code),
            None => ServiceState::Running,
        })
    }

    fn memory(&mut self) -> Result<Option<Reading>, sequester::Error> {
        Ok(None)
    }

    fn tail(&mut self) -> Result<Vec<u8>, sequester::Error> {
        Ok(self.stderr_tail.clone())
    }

    fn stop(&mut self) -> Result<Stopped, sequester::Error> {
        if !self.stopped {
            self.stopped = true;
            self.events.lock().unwrap().push("stop".to_string());
        }
        if self.unreadable {
            return Err(sequester::Error::Machine(io::Error::other("no memory")));
        }
        Ok(Stopped {
            peak_memory: self.peak_memory,
            peak_footprint: self.footprint,
            group_peak_memory: None,
            group_peak_footprint: None,
            group_unread: 0,
        })
    }
}

impl Drop for FakeService {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[derive(Default)]
pub(crate) struct Scripted {
    /// The tree footprint every command reports, when a test gives one (ADR 23x5).
    pub(crate) tree_footprint: Option<u64>,
    pub(crate) replies: Mutex<VecDeque<Reply>>,
    pub(crate) calls: Mutex<Vec<(Vec<String>, Option<Duration>)>>,
    pub(crate) services: Mutex<VecDeque<Svc>>,
    /// The replies of each predictor, by its program. A predictor with no reply left prints
    /// `{"total": 2}`.
    pub(crate) predictors: Mutex<BTreeMap<String, VecDeque<Reply>>>,
    /// "start <command>", "predict <program>", "run" and "stop", in the order they happened.
    pub(crate) events: Arc<Mutex<Vec<String>>>,
    /// The variables each executed program was given, in order.
    pub(crate) envs: Mutex<Vec<Vec<(String, String)>>>,
    /// Where each executed program's standard output was sent, in order.
    pub(crate) stdouts: Mutex<Vec<sequester::Stdout>>,
}

impl Scripted {
    pub(crate) fn with(replies: Vec<Reply>) -> Self {
        Scripted {
            replies: Mutex::new(replies.into()),
            ..Scripted::default()
        }
    }

    pub(crate) fn with_tree_footprint(mut self, bytes: u64) -> Self {
        self.tree_footprint = Some(bytes);
        self
    }

    pub(crate) fn with_services(self, services: Vec<Svc>) -> Self {
        *self.services.lock().unwrap() = services.into();
        self
    }

    pub(crate) fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }

    fn with_tree(&self, mut execution: Execution) -> Execution {
        execution.tree_peak_footprint = self.tree_footprint;
        execution
    }

    pub(crate) fn with_predictor(self, program: &str, replies: Vec<Reply>) -> Self {
        self.predictors
            .lock()
            .unwrap()
            .insert(program.to_string(), replies.into());
        self
    }

    pub(crate) fn reply(reply: Reply) -> Result<Execution, sequester::Error> {
        match reply {
            Reply::Finished {
                stdout,
                code,
                timed_out,
            } => Ok(Execution {
                stdout: stdout.as_bytes().to_vec(),
                stderr_tail: Vec::new(),
                code,
                elapsed: Duration::from_millis(250),
                peak_memory: Some(2 * 1_048_576),
                tree_peak_footprint: None,
                timed_out,
            }),
            Reply::Took { stdout, millis } => Ok(Execution {
                stdout: stdout.into_bytes(),
                stderr_tail: Vec::new(),
                code: Some(0),
                elapsed: Duration::from_millis(millis),
                peak_memory: Some(2 * 1_048_576),
                tree_peak_footprint: None,
                timed_out: false,
            }),
            Reply::NotStarted => Err(sequester::Error::not_started(io::Error::from(
                io::ErrorKind::NotFound,
            ))),
            Reply::Interrupted => Err(sequester::Error::Interrupted),
        }
    }
}

/// The command line of a start, as words.
pub(crate) fn words(start: &Start) -> Vec<String> {
    std::iter::once(start.program())
        .chain(start.arguments())
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

impl Program for Scripted {
    fn execute(
        &self,
        start: &Start,
        limit: Option<Duration>,
    ) -> Result<Execution, sequester::Error> {
        let words = words(start);
        let program: String = start.program().to_string_lossy().into_owned();
        if let Some(replies) = self.predictors.lock().unwrap().get_mut(&program) {
            self.events
                .lock()
                .unwrap()
                .push(format!("predict {program}"));
            return Self::reply(replies.pop_front().unwrap_or(ok(r#"{"total": 2}"#)))
                .map(|execution| self.with_tree(execution));
        }
        self.calls.lock().unwrap().push((words, limit));
        self.stdouts.lock().unwrap().push(start.stdout_to());
        self.envs.lock().unwrap().push(
            start
                .env_changes()
                .iter()
                .filter_map(|(k, v)| {
                    Some((
                        k.to_string_lossy().into_owned(),
                        v.as_ref()?.to_string_lossy().into_owned(),
                    ))
                })
                .collect(),
        );
        self.events.lock().unwrap().push("run".to_string());
        match self.replies.lock().unwrap().pop_front() {
            Some(reply) => Self::reply(reply).map(|execution| self.with_tree(execution)),
            None => panic!("the program was started more often than scripted"),
        }
    }

    fn start(&self, start: &Start) -> Result<Box<dyn Service>, sequester::Error> {
        let words = words(start);
        let behaviour = self.services.lock().unwrap().pop_front().unwrap_or(Svc::Up);
        if let Svc::CannotStart = behaviour {
            return Err(sequester::Error::not_started(io::Error::from(
                io::ErrorKind::NotFound,
            )));
        }
        self.events
            .lock()
            .unwrap()
            .push(format!("start {}", words.join(" ")));
        Ok(Box::new(FakeService {
            exit: match behaviour {
                Svc::Exits(code) | Svc::ExitsWithTail { code, .. } => Some(code),
                _ => None,
            },
            exit_after: match behaviour {
                Svc::ExitsAfter { after, code } => Some((after, code)),
                _ => None,
            },
            state_checks: 0,
            events: self.events.clone(),
            stopped: false,
            unreadable: matches!(behaviour, Svc::Unreadable),
            footprint: match behaviour {
                Svc::NoFootprint => None,
                _ => Some(FOOTPRINT_BYTES),
            },
            peak_memory: match behaviour {
                Svc::NoPeakMemory => None,
                _ => Some(SERVICE_BYTES),
            },
            stderr_tail: match behaviour {
                Svc::UpWithTail(tail) | Svc::ExitsWithTail { tail, .. } => tail.to_vec(),
                _ => Vec::new(),
            },
        }))
    }
}

pub(crate) const OUTPUT: &str = r#"{"measurement":"x","conditions":{"engine":"llama"},"observations":[{"name":"prompt_ms","kind":"number","value":8944,"unit":"ms","better":"lower"}]}"#;
pub(crate) const SERVICE: &str = "[service]\ncommand = [\"srv\", \"{model}\"]\nready = \"http://example.test/health\"\nready_timeout = \"5m\"\n";
pub(crate) const PREDICTOR: &str = "[[prediction]]\nname = \"estimate\"\nof = \"service_peak_memory\"\ncommand = [\"predict\", \"{model}\"]\nvalue = \"/total\"\nunit = \"MiB\"\n";

pub(crate) fn ok(stdout: &'static str) -> Reply {
    Reply::Finished {
        stdout,
        code: Some(0),
        timed_out: false,
    }
}

pub(crate) fn spec(extra: &str) -> Spec {
    Spec::parse(&format!(
        "spec = 1\nmeasurement = \"cold-load\"\ncommand = [\"bench\", \"{{model}}\"]\ntimeout = \"10m\"\nrepeat = 2\nwarmup = 1\nconditions = {{ cache = \"cold\" }}\n{extra}\n[grid]\nmodel = [\"a\", \"b\"]\n"
    ))
    .expect("a valid spec")
}

pub(crate) fn copies_spec(copies: u32, extra: &str) -> Spec {
    Spec::parse(&format!(
        "spec = 1\nmeasurement = \"many\"\ncommand = [\"bench\"]\ntimeout = \"10m\"\nrepeat = 1\ncopies = {copies}\n{extra}"
    ))
    .expect("a valid spec")
}

/// An HTTP port that must not be asked: for specs without a URL, and for commands that fail.
pub(crate) struct NoHttp;

impl HttpClient for NoHttp {
    fn send(&self, request: &Request, _: Duration) -> io::Result<HttpReply> {
        panic!("no request was expected, got one for {}", request.url)
    }
}

/// An HTTP port that answers with one status and fixed times.
pub(crate) struct FixedHttp(pub(crate) u16);

impl HttpClient for FixedHttp {
    fn send(&self, _: &Request, _: Duration) -> io::Result<HttpReply> {
        Ok(HttpReply {
            status: self.0,
            first_byte: Duration::from_millis(3),
            total: Duration::from_millis(5),
        })
    }
}

/// An HTTP port that never answers.
pub(crate) struct NeverReady;

impl HttpClient for NeverReady {
    fn send(&self, _: &Request, _: Duration) -> io::Result<HttpReply> {
        Err(io::Error::from(io::ErrorKind::ConnectionRefused))
    }
}

/// An HTTP port that refuses the first `n` requests and then answers 200.
pub(crate) struct ReadyAfter(pub(crate) StdCell<u32>);

impl HttpClient for ReadyAfter {
    fn send(&self, _: &Request, _: Duration) -> io::Result<HttpReply> {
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

/// An HTTP port that answers 200 and logs each request into the program's events: "ready" for
/// a GET of the ready URL, and "request METHOD BODY" for the spec's request.
pub(crate) struct LoggingHttp(pub(crate) Arc<Mutex<Vec<String>>>);

impl HttpClient for LoggingHttp {
    fn send(&self, request: &Request, _: Duration) -> io::Result<HttpReply> {
        let event = if request.url.ends_with("/health") {
            "ready".to_string()
        } else {
            let body = request.body.as_ref().map_or(String::new(), |body| {
                format!(
                    " {} {}",
                    body.content_type,
                    String::from_utf8_lossy(&body.bytes)
                )
            });
            format!("request {:?}{body}", request.method)
        };
        self.0.lock().unwrap().push(event);
        Ok(HttpReply {
            status: 200,
            first_byte: Duration::from_millis(1),
            total: Duration::from_millis(2),
        })
    }
}

pub(crate) fn runner_with<'a>(
    program: &'a (dyn Program + Sync),
    http: &'a dyn HttpClient,
) -> Runner<'a> {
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
        batch: "b1".to_string(),
        seed: 1,
        spec_dir: None,
    }
}

pub(crate) fn runner(program: &(dyn Program + Sync)) -> Runner<'_> {
    runner_with(program, &NoHttp)
}

pub(crate) fn run_all(
    spec: &Spec,
    program: &(dyn Program + Sync),
    store: &mut InMemoryStore,
) -> Result<Vec<RecordedRun>, RunnerError> {
    runner(program).run(spec, store, &mut |_| {})
}

pub(crate) fn run_with_http(
    spec: &Spec,
    program: &Scripted,
    http: &dyn HttpClient,
    store: &mut InMemoryStore,
) -> Result<Vec<RecordedRun>, RunnerError> {
    runner_with(program, http).run(spec, store, &mut |_| {})
}

pub(crate) fn names(store: &InMemoryStore, id: RunId) -> Vec<String> {
    let run = store.get(id).unwrap();
    run.data
        .observations
        .iter()
        .map(|o| o.name.clone())
        .collect()
}

pub(crate) fn observation(store: &InMemoryStore, id: RunId, name: &str) -> Option<Value> {
    let run = store.get(id).unwrap();
    run.data
        .observations
        .iter()
        .find(|o| o.name == name)
        .map(|o| o.value.clone())
}

pub(crate) fn six_ok() -> Vec<Reply> {
    (0..6).map(|_| ok(OUTPUT)).collect()
}

pub(crate) fn assert_as_listed(own: Vec<&Observation>, rules: &[CopiesRule]) {
    let mut recorded_names: Vec<&str> = own.iter().map(|o| o.name.as_str()).collect();
    let mut listed: Vec<&str> = RECORDED
        .iter()
        .filter(|r| rules.contains(&r.copies))
        .map(|r| r.name)
        .collect();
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
                let named = match better {
                    Direction::LowerIsBetter => "lower",
                    Direction::HigherIsBetter => "higher",
                    Direction::NoPreference => "none",
                };
                assert_eq!(entry.better, named, "{}", entry.name);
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
