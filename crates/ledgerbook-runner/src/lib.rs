//! The runner of ledgerbook (ADR dz8c, ADR 23x5). It runs every cell of a spec through the
//! [`Program`] port, reads the run each command prints, and records it through the [`RunStore`]
//! port. A run that fails is recorded too, with `passed` false, so a grid that fails is visible in
//! the store.
//!
//! When the spec names a service, the runner starts it, waits until it answers, runs the command
//! while it is up, and stops it: once per cell, or around every run. Dropping the service stops it,
//! so every way out of a cell stops it, including an error and an interruption.
//!
//! A run, in order: its predictors, its service (with a run lifetime), its command, its request (its
//! body read from its file, if it has one), the stop of its service, and its record. Each
//! prediction is paired with the run's value of the observation it predicts.
//!
//! The spec sets the measurement, the group and the conditions. A run's output may add observations
//! and conditions; the spec's values win over the output's conditions, and an output may not use the
//! names of the runner's own observations or of the spec's predictions. With `[[observe]]` entries
//! the output is read as any JSON document, and each entry records one value (ADR dz8c).
//!
//! With `copies`, each run starts that many copies of the command at once, each on a thread of its
//! own, released together, and records one run for them: the time until the last ended, the spread
//! of the copies' times, how many passed, and the median, the largest and the sum of each number
//! every passing copy gave in one unit (ADR dz8c).
//!
//! ADR dz8c: with `output = "lines"`, the command prints a run on each line, one JSON document on
//! each, and each line is recorded as a run of its own as soon as sequester hands it over, so a
//! command that is stopped keeps the runs it printed. An execution that fails adds one run that did
//! not pass. Such runs have no `wall_time` or `peak_memory`, which belong to the process.
//!
//! ADR yufv: a spec's `setup` runs once before the first run, its `prepare` before every run and
//! its `cleanup` after every run, none of them timed; its `env` is given to the command and to
//! those steps; its runs go cell by cell, round by round, or shuffled by a seed; and every run
//! records its batch, its order, and the conditions read at the start (the source's commit, the
//! spec's `conditions_from` and `digests`).

// Every public item is documented: a product that depends on ledgerbook reads this API in rustdoc.
#![warn(missing_docs)]

use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::sync::{Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use sequester::{wait_ready, Execution, Program, Readiness, Service, ServiceState, Start, Stopped};

use ledgerbook::domain::{check_name, Conditions, Direction, Observation, RunData, RunId, Value};
use ledgerbook::error::RecordError;
use ledgerbook::store::{record, RunStore};
use ledgerbook::summary::spread;
use ledgerbook::unit::{convert, convertible};
use ledgerbook::workflow::{run_order, Order, BATCH};
use ledgerbook_run::{command_line, read_run, LineReader};
use ledgerbook_spec::{
    sha256_reader, BodySource, Cell, CellRequest, Lifetime, ObserveKind, PredictionSpec, Spec,
    SpecError, SpecOrder, MAX_LINES, MAX_LINE_BYTES, VERSION,
};

/// The method of the request the [`HttpClient`] port sends, as the spec gives it.
pub use ledgerbook_spec::Method;

/// A request the [`HttpClient`] port sends: the spec's request for one cell, with its body's bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The method.
    pub method: Method,
    /// The URL.
    pub url: String,
    /// The body, when the request has one.
    pub body: Option<Body>,
}

/// The body of a [`Request`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Body {
    /// Its content type, such as `application/json`.
    pub content_type: String,
    /// Its bytes: the spec's `body`, or the contents of its `body_file`.
    pub bytes: Vec<u8>,
}

impl Request {
    /// A GET of `url`, with no body, such as the request that asks whether a service is ready.
    pub fn get(url: &str) -> Request {
        Request {
            method: Method::Get,
            url: url.to_string(),
            body: None,
        }
    }
}

/// The largest body file the runner reads: 64 MiB (ADR 23x5).
pub const MAX_BODY_FILE: u64 = 64 * 1_048_576;

/// The condition that records the path of the request's body file (ADR 23x5).
const HTTP_BODY_FILE: &str = "http_body_file";

/// The observation names the runner records itself.
const WALL_TIME: &str = "wall_time";
const COMPLETED: &str = "completed";
const PEAK_MEMORY: &str = "peak_memory";
const HTTP_FIRST_BYTE: &str = "http_first_byte";
const HTTP_TOTAL: &str = "http_total";
const SERVICE_READY: &str = "service_ready";
const SERVICE_PEAK_MEMORY: &str = "service_peak_memory";
const SERVICE_PEAK_FOOTPRINT: &str = "service_peak_footprint";
const TREE_PEAK_FOOTPRINT: &str = "tree_peak_footprint";
const COPY_TIME_MEDIAN: &str = "copy_time_median";
const COPY_TIME_MAX: &str = "copy_time_max";
const COPIES_PASSED: &str = "copies_passed";
const MS: &str = "ms";
/// The unit of `copies_passed`.
const COPIES_UNIT: &str = "copies";
const MIB: &str = "MiB";
const BYTES: &str = "bytes";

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
    /// Which way a number is better, `lower` or `higher`, and `none` for a flag.
    pub better: &'static str,
    /// Whether it is recorded by a spec with `copies`, by one without, or by both (ADR dz8c).
    pub copies: CopiesRule,
    /// When the runner records it, for people.
    pub when: &'static str,
    /// The only operating system it is recorded on, as `std::env::consts::OS` names it (such as
    /// `macos`), or `None` when it is recorded on every system.
    pub os: Option<&'static str>,
    /// Whether runs of a spec can record it, on a system where it is recorded: false when the spec
    /// lacks what it measures, such as a command or a request.
    pub in_spec: fn(&Spec) -> bool,
}

impl Recorded {
    /// Whether runs of `spec` record it on this system: the spec has what it measures, and this is
    /// a system it is recorded on.
    pub fn recorded_by(&self, spec: &Spec) -> bool {
        self.os.is_none_or(|os| os == std::env::consts::OS) && (self.in_spec)(spec)
    }
}

/// Whether an observation the runner records is recorded by a spec with `copies`, by one without,
/// or by both (ADR dz8c).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopiesRule {
    /// By a spec with `copies` and by one without.
    Both,
    /// Only by a spec without `copies`.
    Without,
    /// Only by a spec with `copies`.
    With,
}

impl CopiesRule {
    /// The rule's name, as `ledgerbook schema` prints it: `both`, `without` or `with`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::Without => "without",
            Self::With => "with",
        }
    }
}

fn has_command_of_one_run(spec: &Spec) -> bool {
    spec.has_command() && !spec.has_lines()
}

fn has_command_without_copies(spec: &Spec) -> bool {
    has_command_of_one_run(spec) && !spec.has_copies()
}

fn has_copies(spec: &Spec) -> bool {
    spec.has_copies()
}

fn always(_: &Spec) -> bool {
    true
}

fn has_run_service(spec: &Spec) -> bool {
    spec.service
        .as_ref()
        .is_some_and(|service| service.lifetime == Lifetime::Run)
}

fn has_service(spec: &Spec) -> bool {
    spec.service.is_some()
}

fn has_request(spec: &Spec) -> bool {
    spec.http.is_some()
}

/// Every observation the runner records itself in a spec run.
pub const RECORDED: &[Recorded] = &[
    Recorded {
        name: WALL_TIME,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        copies: CopiesRule::Both,
        when: "Whenever the command ran: the time from starting it until it ended. With copies: from releasing the copies until the last one ended. Not with output lines, since the time of the process is not the time of one of its runs.",
        os: None,
        in_spec: has_command_of_one_run,
    },
    Recorded {
        name: PEAK_MEMORY,
        kind: "number",
        unit: Some(MIB),
        better: "lower",
        copies: CopiesRule::Without,
        when: "Whenever the command ran, without copies, when sequester gives the figure: the largest resident memory it used. On macOS the kernel's figure also covers the processes the command waited for (sequester ADR k6dh). Not with copies, since one process's memory does not stand for the copies, nor with output lines, since it does not stand for one run.",
        os: None,
        in_spec: has_command_without_copies,
    },
    Recorded {
        name: TREE_PEAK_FOOTPRINT,
        kind: "number",
        unit: Some(MIB),
        better: "lower",
        copies: CopiesRule::Without,
        when: "On macOS only, whenever the command ran, without copies, when sequester gives the figure: the largest, over samples taken every 5 ms while the command ran, of the physical footprint of the command's process and of every process below it by parent id. A lower bound of the tree's peak (sequester ADR k6dh; ledgerbook ADR 23x5).",
        os: Some("macos"),
        in_spec: has_command_without_copies,
    },
    Recorded {
        name: COMPLETED,
        kind: "flag",
        unit: None,
        better: "none",
        copies: CopiesRule::Both,
        when: "Always: true when the service, if any, was ready, the command, if any, exited 0 in time and printed a run (with [[observe]], JSON in which every pointer found a value of its kind), the spec's http request, if any, answered 2xx, and every predictor gave its number. With copies: true only when every copy passed. With output lines: true for a line that is a run (with [[observe]], JSON in which every pointer found a value of its kind); false for a line that is not, and for the one run added when the execution failed, past a limit, printed no line, or its prepare or cleanup failed.",
        os: None,
        in_spec: always,
    },
    Recorded {
        name: SERVICE_READY,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        copies: CopiesRule::Without,
        when: "When the spec's service has lifetime run: the time from starting the service until its ready URL answered 2xx.",
        os: None,
        in_spec: has_run_service,
    },
    Recorded {
        name: SERVICE_PEAK_MEMORY,
        kind: "number",
        unit: Some(MIB),
        better: "lower",
        copies: CopiesRule::Without,
        when: "When the spec has a service, whether the run passed or not, when sequester gives the figure: the largest resident memory of the service's own process, from its start until it was stopped. With a cell lifetime it is the same on every run of the cell. A process the service starts is not counted.",
        os: None,
        in_spec: has_service,
    },
    Recorded {
        name: SERVICE_PEAK_FOOTPRINT,
        kind: "number",
        unit: Some(MIB),
        better: "lower",
        copies: CopiesRule::Without,
        when: "On macOS only, when the spec has a service, whether the run passed or not: the kernel's lifetime peak of the physical footprint of the service's own process, as /usr/bin/time -l reports it, read after it ended. It counts the GPU memory the process held, which resident memory does not. With a cell lifetime it is the same on every run of the cell. A process the service starts is not counted.",
        os: Some("macos"),
        in_spec: has_service,
    },
    Recorded {
        name: HTTP_FIRST_BYTE,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        copies: CopiesRule::Without,
        when: "When the spec has http and the run completed: the time from sending the request until the response headers arrived.",
        os: None,
        in_spec: has_request,
    },
    Recorded {
        name: HTTP_TOTAL,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        copies: CopiesRule::Without,
        when: "When the spec has http and the run completed: the time from sending the request until the whole body was read.",
        os: None,
        in_spec: has_request,
    },
    Recorded {
        name: COPY_TIME_MEDIAN,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        copies: CopiesRule::With,
        when: "With copies: the median of the copies' times, each from the copy's start until it ended.",
        os: None,
        in_spec: has_copies,
    },
    Recorded {
        name: COPY_TIME_MAX,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        copies: CopiesRule::With,
        when: "With copies: the largest of the copies' times, each from the copy's start until it ended.",
        os: None,
        in_spec: has_copies,
    },
    Recorded {
        name: COPIES_PASSED,
        kind: "number",
        unit: Some(COPIES_UNIT),
        better: "higher",
        copies: CopiesRule::With,
        when: "With copies: how many copies passed, each exiting 0 in time and printing a run (with [[observe]], JSON in which every pointer found a value of its kind).",
        os: None,
        in_spec: has_copies,
    },
];

/// How the numbers of the copies are combined (ADR dz8c). For each number observation that every
/// copy that passed gave, in one unit and with one direction, a run with copies records one
/// observation per row: the observation's name followed by the row's suffix, in that unit and with
/// that direction. The table is what `ledgerbook schema` lists, and a test keeps it equal to what a
/// run with copies records.
pub struct Combined {
    /// What follows the observation's name, such as `_median`.
    pub suffix: &'static str,
    /// What the combined number is, for people.
    pub when: &'static str,
    /// Combines the copies' numbers, of which there is at least one.
    pub combine: fn(&[f64]) -> f64,
}

fn median(values: &[f64]) -> f64 {
    spread(values).map_or(f64::NAN, |spread| spread.median)
}

fn largest(values: &[f64]) -> f64 {
    spread(values).map_or(f64::NAN, |spread| spread.max)
}

fn sum(values: &[f64]) -> f64 {
    values.iter().sum()
}

/// Every way the runner combines the numbers of the copies.
pub const COMBINED: &[Combined] = &[
    Combined {
        suffix: "_median",
        when: "The median of the number over the copies that passed.",
        combine: median,
    },
    Combined {
        suffix: "_max",
        when: "The largest of the number over the copies that passed.",
        combine: largest,
    },
    Combined {
        suffix: "_sum",
        when: "The sum of the number over the copies that passed. For memory peaks it is an upper bound of the memory held at one time: the peaks need not coincide.",
        combine: sum,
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
    /// Whether the run completed.
    pub completed: bool,
}

#[derive(Debug)]
/// Why a spec could not be run to its end.
pub enum RunnerError {
    /// The spec cannot be run: its grid, its placeholders or its predictions are wrong.
    Spec(SpecError),
    /// A command could not be started. The runs recorded before it stay recorded.
    NotStarted(sequester::Error),
    /// The service program could not be started, or its state or its memory could not be read.
    ServiceNotStarted(sequester::Error),
    /// A run could not be stored.
    Record(RecordError),
    /// What runs once before the first run failed (ADR yufv): the spec's `setup`, a command of its
    /// `conditions_from`, or a file of its `digests`. Nothing was recorded.
    SetupFailed(String),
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
            Self::SetupFailed(reason) => write!(f, "{reason}; nothing was recorded"),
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

/// The result of one HTTP request, with its two times (ADR 23x5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpReply {
    /// The HTTP status code.
    pub status: u16,
    /// From sending the request until the response headers have arrived.
    pub first_byte: Duration,
    /// From sending the request until the whole body has been read.
    pub total: Duration,
}

/// The port for an HTTP request, for the spec's `http` request and its service's `ready` URL. The
/// adapter is `ledgerbook-http`; tests use a fake.
pub trait HttpClient {
    /// Sends `request` with its method, and its body with its content type, for at most `limit`, and
    /// reads the whole reply. An error means the request did not complete.
    fn send(&self, request: &Request, limit: Duration) -> io::Result<HttpReply>;

    /// Sends a readiness probe request. Implementations may isolate probes from the connection
    /// pool used by timed measurement requests.
    fn probe(&self, request: &Request, limit: Duration) -> io::Result<HttpReply> {
        self.send(request, limit)
    }

    /// Sends a timed request while honoring `interrupted`. Returns an [`io::ErrorKind::Interrupted`]
    /// error if cancellation is requested before or during the request.
    fn send_interruptible(
        &self,
        request: &Request,
        limit: Duration,
        interrupted: &dyn Fn() -> bool,
    ) -> io::Result<HttpReply> {
        if interrupted() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"));
        }
        self.send(request, limit)
    }
}

/// Checks what a spec says about the runner's own observations, which the spec's parser cannot know:
/// a prediction's name is not one the runner records, and its `of` is a number that runs of this
/// spec record, in a unit its prediction converts to. [`Runner::run`] checks it before anything
/// runs; a caller that only reads a spec checks it too, so a spec is refused when it is read.
pub fn check(spec: &Spec) -> Result<(), SpecError> {
    for entry in &spec.observe {
        let name = &entry.name;
        if is_runner_name(name) {
            return Err(SpecError::Invalid(format!(
                "observe name '{name}' is an observation the runner records"
            )));
        }
        if !spec.has_copies() || !matches!(entry.kind, ObserveKind::Number { .. }) {
            continue;
        }
        for combined in COMBINED {
            let recorded = format!("{name}{}", combined.suffix);
            if check_name(&recorded).is_err() {
                return Err(SpecError::Invalid(format!(
                    "observe name '{name}' is too long: with copies, {recorded} must be an observation name"
                )));
            }
            if is_runner_name(&recorded) {
                return Err(SpecError::Invalid(format!(
                    "observe name '{name}': with copies, {recorded} is an observation the runner records"
                )));
            }
        }
    }
    for prediction in &spec.predictions {
        let name = &prediction.name;
        if is_runner_name(name) {
            return Err(SpecError::Invalid(format!(
                "prediction name '{name}' is an observation the runner records"
            )));
        }
        match RECORDED.iter().find(|r| r.name == prediction.of) {
            Some(recorded) => {
                let Some(unit) = recorded.unit else {
                    return Err(SpecError::Invalid(format!(
                        "prediction '{name}': of '{}' is a {}, not a number",
                        recorded.name, recorded.kind
                    )));
                };
                if !recorded.recorded_by(spec) {
                    return Err(SpecError::Invalid(format!(
                        "prediction '{name}': runs of this spec do not record '{}' ({})",
                        recorded.name, recorded.when
                    )));
                }
                check_units(prediction, unit)?;
            }
            None if !spec.has_command() => {
                return Err(SpecError::Invalid(format!(
                    "prediction '{name}': of '{}' is not an observation the runner records, and the spec has no command to print it",
                    prediction.of
                )));
            }
            None if !spec.observe.is_empty() => {
                match spec.observe.iter().find(|o| o.name == prediction.of) {
                    Some(entry) => match &entry.kind {
                        ObserveKind::Number { unit, .. } => check_units(prediction, unit)?,
                        other => {
                            return Err(SpecError::Invalid(format!(
                                "prediction '{name}': of '{}' is a {}, not a number",
                                prediction.of,
                                other.name()
                            )))
                        }
                    },
                    None => {
                        return Err(SpecError::Invalid(format!(
                            "prediction '{name}': of '{}' is neither an observation the runner records nor an [[observe]] entry of the spec",
                            prediction.of
                        )))
                    }
                }
            }
            // The command prints it; its unit is checked when it does.
            None => {}
        }
    }
    Ok(())
}

fn check_units(prediction: &PredictionSpec, of_unit: &str) -> Result<(), SpecError> {
    if convertible(&prediction.unit, of_unit) {
        Ok(())
    } else {
        Err(SpecError::Invalid(format!(
            "prediction '{}': its unit '{}' is not the unit '{of_unit}' of '{}', and they are not both memory units (bytes, KiB, MiB, GiB)",
            prediction.name, prediction.unit, prediction.of
        )))
    }
}

/// A service that is still running: it answered, or it did not and is held only to be stopped.
struct Up {
    service: Box<dyn Service>,
    ready_after: Duration,
}

/// What came of starting the service of a cell or a run.
enum Bring {
    NoService,
    Up(Up),
    /// It exited, or was not ready in time. The reason is for people. The service is held so that
    /// stopping it reads its memory.
    Down {
        reason: String,
        service: Box<dyn Service>,
    },
}

/// What a command's output gave: the observations and conditions of the run it printed, or the values
/// the spec's `[[observe]]` entries read from its JSON, with no conditions.
struct Printed {
    conditions: Conditions,
    observations: Vec<Observation>,
    /// The time the output gives its run, or the time it was read when it gives none.
    recorded_at_ms: i64,
}

/// What one attempt at a run came to. A fact that was not measured is `None`.
struct Attempt {
    /// The time the command took; with copies, from their release until the last one ended.
    elapsed: Option<Duration>,
    /// The largest resident memory of the command, in bytes.
    peak_memory: Option<u64>,
    /// The command's sampled process-tree footprint, in bytes, on macOS (ledgerbook ADR 23x5).
    tree_peak_footprint: Option<u64>,
    /// The time the service took to answer, when it was started for this run.
    service_ready: Option<Duration>,
    /// What the service used, when it was started for this run.
    service: Option<Stopped>,
    /// The request's times, when the spec names a request and it passed.
    http: Option<HttpReply>,
    /// What the command's output gave (`None` for a spec without a command, and with copies), when
    /// the run passed; otherwise the reason it did not.
    outcome: Result<Option<Printed>, String>,
    /// Each prediction's number, in the predictor's unit, or why it has none; in the spec's order.
    predictions: Vec<Result<f64, String>>,
    /// With copies, what the runner recorded of them, whether the run passed or not.
    copies: Option<Copied>,
    /// The time the run is recorded with, when it is not the time it is recorded: a line's (ADR
    /// dz8c).
    recorded_at_ms: Option<i64>,
}

impl Attempt {
    /// A run whose command never ran, because its service did not come up.
    fn not_run(reason: String, predictions: Vec<Result<f64, String>>) -> Attempt {
        Attempt {
            elapsed: None,
            peak_memory: None,
            tree_peak_footprint: None,
            service_ready: None,
            service: None,
            http: None,
            outcome: Err(reason),
            predictions,
            copies: None,
            recorded_at_ms: None,
        }
    }

    /// Why the run did not pass: the reason of its command, service or request, then of each
    /// predictor that failed. `None` when it passed.
    fn reason(&self) -> Option<String> {
        let reasons: Vec<&str> = self
            .outcome
            .as_ref()
            .err()
            .into_iter()
            .chain(self.predictions.iter().filter_map(|p| p.as_ref().err()))
            .map(String::as_str)
            .collect();
        (!reasons.is_empty()).then(|| reasons.join("; "))
    }
}

/// Runs specs. The caller provides the ports, the clock, the conditions every run has (such as the
/// operating system), and the spec's identity.
pub struct Runner<'a> {
    /// How programs and services are started. It is shared by the threads of a run's copies.
    pub program: &'a (dyn Program + Sync),
    /// The time in milliseconds since 1970, for each run.
    pub clock: &'a dyn Fn() -> i64,
    /// The conditions of the machine, as `machine_conditions` of `ledgerbook-run` gives them.
    pub machine: Conditions,
    /// The SHA-256 of the spec's bytes, recorded with each run.
    pub spec_sha256: String,
    /// How a request is sent.
    pub http: &'a dyn HttpClient,
    /// How long to wait between two readiness requests.
    pub poll: Duration,
    /// Whether the user interrupted. Checked between attempts and while a service starts.
    pub interrupted: &'a dyn Fn() -> bool,
    /// The batch this run of the spec is (ADR yufv), recorded as the condition `batch`.
    pub batch: String,
    /// The seed of a shuffled order when the spec gives none, recorded as `order_seed`.
    pub seed: u64,
    /// The folder of the spec file, for the source's conditions (`git_commit`, `git_dirty`) and the
    /// paths of `digests`; `None` reads neither from a repository and takes paths as they are.
    pub spec_dir: Option<std::path::PathBuf>,
}

/// Where a recorded run goes, and how it is reported: the spec's shared conditions, the store, the
/// progress, and the run's place (its cell, of how many, and its repetition).
struct Keeping<'k> {
    shared: &'k Shared,
    store: &'k mut dyn RunStore,
    progress: &'k mut dyn FnMut(&str),
    at: (usize, usize, u32),
}

/// A run that a command printing lines gave, held until the cell's service has stopped, so that
/// it carries the service's peak memory (ADR 23x5). `line` is the line's number, or none for a run
/// that did not pass as a whole.
struct Pending {
    repetition: u32,
    line: Option<usize>,
    attempt: Attempt,
}

/// What one spec's runs share, read before the first run (ADR yufv).
struct Shared {
    /// The conditions read at the start, and the runner's own: batch, order, seed.
    conditions: Conditions,
}

/// Pre-expanded per-cell configuration cached across warm-up runs and repeats.
struct CellPlan {
    position: usize,
    argv: Option<Vec<OsString>>,
    command_line: Option<String>,
    env: Vec<(String, String)>,
    prepare: Option<Vec<OsString>>,
    cleanup: Option<Vec<OsString>>,
    service_command: Option<Vec<OsString>>,
    service_line: Option<String>,
    request_template: Option<CellRequest>,
    cached_request: Option<Result<Request, String>>,
    body_file: Option<String>,
    group: Option<String>,
    conditions: Conditions,
    copies: Option<u32>,
    predictions: Vec<(String, Vec<OsString>, String)>,
}

impl CellPlan {
    fn build(spec: &Spec, position: usize, cell: &Cell) -> Result<Self, SpecError> {
        let argv = spec.command_for(cell)?.map(to_os);
        let cmd_line = argv.as_deref().map(command_line);
        let env = spec.env_for(cell)?;
        let prepare = spec.prepare_for(cell)?.map(to_os);
        let cleanup = spec.cleanup_for(cell)?.map(to_os);
        let service_command = spec.service_command_for(cell)?.map(to_os);
        let service_line = service_command.as_deref().map(command_line);
        let request_template = spec.request_for(cell)?;
        let body_file = request_template
            .as_ref()
            .and_then(CellRequest::body_file)
            .map(str::to_string);
        let group = spec.group_for(cell)?;
        let conditions = spec.conditions_for(cell);
        let copies = spec.copies_for(cell)?;
        let mut predictions = Vec::with_capacity(spec.predictions.len());
        for prediction in &spec.predictions {
            let cmd = to_os(prediction.command_for(cell)?);
            let line = command_line(&cmd);
            predictions.push((prediction.condition(), cmd, line));
        }
        Ok(Self {
            position,
            argv,
            command_line: cmd_line,
            env,
            prepare,
            cleanup,
            service_command,
            service_line,
            request_template,
            cached_request: None,
            body_file,
            group,
            conditions,
            copies,
            predictions,
        })
    }

    fn request(&mut self) -> Option<Result<&Request, &str>> {
        if self.cached_request.is_none() {
            let template = self.request_template.as_ref()?;
            self.cached_request = Some(with_bytes(template));
        }
        self.cached_request
            .as_ref()
            .map(|res| res.as_ref().map_err(String::as_str))
    }
}

/// Checks whether a cell-lifetime service is still running; if it has exited, transitions it into
/// `Bring::Down` so subsequent warm-ups and repeats do not run against a dead service.
fn check_cell_service(service: &mut Option<Bring>) -> Result<(), RunnerError> {
    let Some(Bring::Up(up)) = service.as_mut() else {
        return Ok(());
    };
    match up.service.state().map_err(RunnerError::ServiceNotStarted)? {
        ServiceState::Running => Ok(()),
        ServiceState::Exited(code) => {
            let reason = match code {
                Some(code) => format!("the service exited with code {code} while running"),
                None => "the service was killed while running".to_string(),
            };
            if let Some(Bring::Up(up)) = service.take() {
                *service = Some(Bring::Down {
                    reason,
                    service: up.service,
                });
            }
            Ok(())
        }
    }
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
        self.run_cells(spec, &[], store, progress)
    }

    /// Runs the cells named by `names` (ADR uehp), or every cell when `names` is empty, as `run`
    /// does. A cell keeps its place in the grid: its runs record it as `cell`, and progress counts
    /// it among all the cells. A name no cell has is refused before anything runs.
    pub fn run_cells(
        &self,
        spec: &Spec,
        names: &[String],
        store: &mut dyn RunStore,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Vec<RecordedRun>, RunnerError> {
        check(spec)?;
        let chosen = spec.cells_named(names)?;
        let total = spec.cells()?.len();
        let mut plans = chosen
            .iter()
            .map(|(position, cell)| CellPlan::build(spec, *position, cell))
            .collect::<Result<Vec<_>, _>>()?;
        let order = match spec.order {
            SpecOrder::Cells => Order::Cells,
            SpecOrder::Interleaved => Order::Interleaved,
            SpecOrder::Shuffled { seed } => Order::Shuffled {
                seed: seed.unwrap_or(self.seed),
            },
        };
        let shared = self.start(spec, order)?;
        let mut recorded = Vec::new();
        if order == Order::Cells {
            for plan in &mut plans {
                let position = plan.position;
                // With a cell lifetime the service is up for the whole cell. Its runs are recorded
                // after it has stopped, so that each carries the service's peak memory (ADR 23x5).
                let mut service = match spec.service.as_ref().map(|service| service.lifetime) {
                    Some(Lifetime::Cell) => Some(self.bring_up(spec, plan)?),
                    _ => None,
                };
                for warmup in 1..=spec.warmup {
                    check_cell_service(&mut service)?;
                    if spec.has_lines() {
                        self.lines(spec, plan, service.as_ref(), 0, &mut |_| Ok(()))?;
                    } else {
                        self.go_steps(spec, plan, service.as_ref())?;
                    }
                    progress(&format!(
                        "cell {position}/{total} warm-up {warmup}/{}",
                        spec.warmup
                    ));
                }
                let mut attempts = Vec::new();
                // With a cell's service up, the runs of a command printing lines wait for its stop, as
                // attempts do (ADR 23x5). Without one, each is kept as its line is read.
                let deferred = matches!(service, Some(Bring::Up(_)) | Some(Bring::Down { .. }));
                let mut found = Vec::new();
                let mut failure = None;
                for repetition in 1..=spec.repeat {
                    if let Err(error) = check_cell_service(&mut service) {
                        failure = Some(error);
                        break;
                    }
                    if spec.has_lines() {
                        let outcome = if deferred {
                            self.lines(spec, plan, service.as_ref(), repetition, &mut |pending| {
                                found.push(pending);
                                Ok(())
                            })
                        } else {
                            self.lines(spec, plan, service.as_ref(), repetition, &mut |pending| {
                                recorded.extend(self.keep_pending(
                                    spec,
                                    plan,
                                    vec![pending],
                                    None,
                                    &shared,
                                    &mut *store,
                                    &mut *progress,
                                    (position, total),
                                )?);
                                Ok(())
                            })
                        };
                        if let Err(error) = outcome {
                            failure = Some(error);
                            break;
                        }
                        continue;
                    }
                    // Without a cell's service a run is recorded as soon as it ends. With one, its
                    // runs wait for the service to stop. An interruption keeps the runs that
                    // completed, and the service is still stopped below.
                    match self.go_steps(spec, plan, service.as_ref()) {
                        Ok(attempt) if service.is_none() => recorded.push(self.keep(
                            spec,
                            plan,
                            attempt,
                            &shared,
                            store,
                            progress,
                            (position, total, repetition),
                        )?),
                        Ok(attempt) => attempts.push((repetition, attempt)),
                        Err(error) => {
                            failure = Some(error);
                            break;
                        }
                    }
                }
                let stopped: Result<Option<Stopped>, RunnerError> = match service {
                    Some(Bring::Up(mut up)) => stop(up.service.as_mut()).map(Some),
                    Some(Bring::Down { mut service, .. }) => stop(service.as_mut()).map(Some),
                    Some(Bring::NoService) | None => Ok(None),
                };
                let stopped = match stopped {
                    Ok(stopped) => stopped,
                    Err(error) => {
                        failure.get_or_insert(error);
                        None
                    }
                };
                for (repetition, mut attempt) in attempts {
                    // A run lifetime's service is stopped by its own attempt, so only a cell's
                    // service result is given to the runs here.
                    if stopped.is_some() {
                        attempt.service = stopped;
                    }
                    recorded.push(self.keep(
                        spec,
                        plan,
                        attempt,
                        &shared,
                        store,
                        progress,
                        (position, total, repetition),
                    )?);
                }
                recorded.extend(self.keep_pending(
                    spec,
                    plan,
                    found,
                    stopped,
                    &shared,
                    store,
                    progress,
                    (position, total),
                )?);
                if let Some(error) = failure {
                    return Err(error);
                }
            }
            return Ok(recorded);
        }
        // Round by round (ADR yufv): the warm-up rounds, then the recorded ones. A service lives for
        // one run here, since a spec with a cell's service needs the cells order.
        for (index, warmup) in run_order(plans.len(), spec.warmup, order) {
            let plan = &mut plans[index];
            let position = plan.position;
            if spec.has_lines() {
                self.lines(spec, plan, None, 0, &mut |_| Ok(()))?;
            } else {
                self.go_steps(spec, plan, None)?;
            }
            progress(&format!(
                "cell {position}/{total} warm-up {warmup}/{}",
                spec.warmup
            ));
        }
        for (index, repetition) in run_order(plans.len(), spec.repeat, order) {
            let plan = &mut plans[index];
            let position = plan.position;
            if spec.has_lines() {
                // Each run is kept as soon as its line is read; an interruption keeps those before it.
                self.lines(spec, plan, None, repetition, &mut |pending| {
                    recorded.extend(self.keep_pending(
                        spec,
                        plan,
                        vec![pending],
                        None,
                        &shared,
                        &mut *store,
                        &mut *progress,
                        (position, total),
                    )?);
                    Ok(())
                })?;
                continue;
            }
            let attempt = self.go_steps(spec, plan, None)?;
            recorded.push(self.keep(
                spec,
                plan,
                attempt,
                &shared,
                store,
                progress,
                (position, total, repetition),
            )?);
        }
        Ok(recorded)
    }

    /// Records one attempt and reports it.
    #[allow(clippy::too_many_arguments)]
    fn keep(
        &self,
        spec: &Spec,
        plan: &CellPlan,
        attempt: Attempt,
        shared: &Shared,
        store: &mut dyn RunStore,
        progress: &mut dyn FnMut(&str),
        (position, total, repetition): (usize, usize, u32),
    ) -> Result<RecordedRun, RunnerError> {
        self.keep_as(
            spec,
            plan,
            attempt,
            Keeping {
                shared,
                store,
                progress,
                at: (position, total, repetition),
            },
            None,
        )
    }

    /// Records one attempt and reports it, as the run of `line` when it is one (ADR dz8c).
    fn keep_as(
        &self,
        spec: &Spec,
        plan: &CellPlan,
        attempt: Attempt,
        Keeping {
            shared,
            store,
            progress,
            at: (position, total, repetition),
        }: Keeping<'_>,
        line: Option<usize>,
    ) -> Result<RecordedRun, RunnerError> {
        let reason = attempt.reason();
        let passed = reason.is_none();
        let mut data = self.run_data(spec, plan, attempt)?;
        for (key, value) in &shared.conditions {
            data.conditions
                .entry(key.clone())
                .or_insert_with(|| value.clone());
        }
        let id = record(store, data).map_err(RunnerError::Record)?;
        let line = line.map(|line| format!(" line {line}")).unwrap_or_default();
        progress(&format!(
            "cell {position}/{total} run {repetition}/{}{line}: {} recorded as {}",
            spec.repeat,
            match &reason {
                None => "completed".to_string(),
                Some(reason) => format!("not completed ({reason})"),
            },
            id.0
        ));
        Ok(RecordedRun {
            id,
            cell: position,
            completed: passed,
        })
    }

    /// One execution of a command that prints a run on each line (ADR dz8c): its `prepare`, the
    /// command, its `cleanup`. Each line is given to `sink` as a run as soon as sequester hands it
    /// over, and one more run that did not pass is given when the execution failed, went past a
    /// limit, printed no line, or its prepare or cleanup failed. A run that `sink` refuses stops
    /// the giving; its error is returned once the command has ended.
    fn lines(
        &self,
        spec: &Spec,
        plan: &CellPlan,
        shared: Option<&Bring>,
        repetition: u32,
        sink: &mut dyn FnMut(Pending) -> Result<(), RunnerError>,
    ) -> Result<(), RunnerError> {
        if (self.interrupted)() {
            return Err(RunnerError::Interrupted);
        }
        if let Some(Bring::Down { reason, .. }) = shared {
            sink(Pending {
                repetition,
                line: None,
                attempt: Attempt::not_run(reason.clone(), vec![]),
            })?;
            return Ok(());
        }
        // A cell without a command prints no lines.
        let Some(argv) = plan.argv.as_deref() else {
            return Ok(());
        };
        let mut reasons = Vec::new();
        // A run that `sink` refuses stops the giving; the error is returned once the command ended.
        let mut failure = None;
        let mut fatal = None;
        let prepared = match plan.prepare.as_deref() {
            Some(prepare) => self.step("prepare", prepare, &plan.env, spec.timeout)?,
            None => None,
        };
        match prepared {
            Some(reason) => reasons.push(reason),
            None => {
                let mut reader = LineReader::new(MAX_LINES, MAX_LINE_BYTES);
                let mut any_line = false;
                let mut each = |number: usize, text: &[u8]| {
                    any_line = true;
                    if failure.is_none() {
                        let pending = Pending {
                            repetition,
                            line: Some(number),
                            attempt: self.line_attempt(spec, number, text),
                        };
                        if let Err(error) = sink(pending) {
                            failure = Some(error);
                        }
                    }
                };
                let executed = Start::from_argv(argv)
                    .map(|start| with_env(start, &plan.env))
                    .and_then(|start| {
                        self.program
                            .execute_streaming(&start, Some(spec.timeout), &mut |bytes| {
                                reader.feed(bytes, &mut each)
                            })
                    });
                match executed {
                    Err(sequester::Error::Interrupted) => {
                        drop(each);
                        fatal = Some(RunnerError::Interrupted);
                    }
                    Err(error) => {
                        drop(each);
                        fatal = Some(started(error));
                    }
                    Ok(execution) => {
                        // A last line with no newline is a line only when the command ended by
                        // itself: one cut off by its limit or a signal may be cut in the middle.
                        let ended_itself = !execution.timed_out && execution.code.is_some();
                        let limit = if ended_itself {
                            reader.finish(&mut each)
                        } else {
                            reader.stopped()
                        };
                        reasons.extend(limit.map(|limit| limit.to_string()));
                        if execution.timed_out || execution.code != Some(0) {
                            reasons
                                .push(format!("the command {}", ended(&execution, spec.timeout)));
                        }
                        if !any_line && reasons.is_empty() {
                            reasons.push("the command printed no line".to_string());
                        }
                    }
                }
            }
        }
        if let Some(cleanup) = plan.cleanup.as_deref() {
            match self.step("cleanup", cleanup, &plan.env, spec.timeout) {
                Ok(Some(reason)) => reasons.push(reason),
                Ok(None) => {}
                Err(error) => {
                    fatal.get_or_insert(error);
                }
            }
        }
        if let Some(error) = failure.or(fatal) {
            return Err(error);
        }
        if !reasons.is_empty() {
            sink(Pending {
                repetition,
                line: None,
                attempt: Attempt::not_run(reasons.join("; "), vec![]),
            })?;
        }
        Ok(())
    }

    /// The attempt of one line of a command that prints a run on each line, as the run it is or as
    /// a run that did not pass, naming the line (ADR dz8c).
    fn line_attempt(&self, spec: &Spec, number: usize, text: &[u8]) -> Attempt {
        let printed = read_output(spec, text, (self.clock)());
        let recorded_at_ms = printed.as_ref().ok().map(|printed| printed.recorded_at_ms);
        Attempt {
            elapsed: None,
            peak_memory: None,
            tree_peak_footprint: None,
            service_ready: None,
            service: None,
            http: None,
            outcome: printed
                .map(Some)
                .map_err(|reason| format!("line {number}: {reason}")),
            predictions: vec![],
            copies: None,
            recorded_at_ms,
        }
    }

    /// Records the runs that a command printing lines gave, in the order they were given. A cell's
    /// service, when it has one, is stopped by now, and its stop is the peak memory of each run
    /// (ADR 23x5).
    #[allow(clippy::too_many_arguments)]
    fn keep_pending(
        &self,
        spec: &Spec,
        plan: &CellPlan,
        found: Vec<Pending>,
        service: Option<Stopped>,
        shared: &Shared,
        store: &mut dyn RunStore,
        progress: &mut dyn FnMut(&str),
        (position, total): (usize, usize),
    ) -> Result<Vec<RecordedRun>, RunnerError> {
        let mut recorded = Vec::new();
        for Pending {
            repetition,
            line,
            mut attempt,
        } in found
        {
            if service.is_some() {
                attempt.service = service;
            }
            recorded.push(self.keep_as(
                spec,
                plan,
                attempt,
                Keeping {
                    shared,
                    store: &mut *store,
                    progress: &mut *progress,
                    at: (position, total, repetition),
                },
                line,
            )?);
        }
        Ok(recorded)
    }

    /// What runs once before the first run (ADR yufv): the source's conditions, the spec's
    /// `conditions_from` and `digests`, then its `setup`. Any failure but the source's stops the
    /// spec before anything is recorded.
    fn start(&self, spec: &Spec, order: Order) -> Result<Shared, RunnerError> {
        if (self.interrupted)() {
            return Err(RunnerError::Interrupted);
        }
        let mut conditions = Conditions::new();
        conditions.insert(BATCH.to_string(), self.batch.clone());
        conditions.insert("order".to_string(), order.name().to_string());
        if let Order::Shuffled { seed } = order {
            conditions.insert("order_seed".to_string(), seed.to_string());
        }
        if let Some(dir) = &self.spec_dir {
            let git = |args: &[&str]| -> Result<Option<String>, RunnerError> {
                if (self.interrupted)() {
                    return Err(RunnerError::Interrupted);
                }
                let mut argv: Vec<OsString> = vec!["git".into(), "-C".into(), dir.into()];
                argv.extend(args.iter().map(OsString::from));
                // Quietly: a folder that is not a repository is not an error to show.
                let execution = match Start::from_argv(&argv)
                    .map(|start| start.stderr(sequester::Stderr::Tail))
                    .and_then(|start| self.program.execute(&start, Some(spec.timeout)))
                {
                    Ok(execution) => execution,
                    Err(sequester::Error::Interrupted) => return Err(RunnerError::Interrupted),
                    Err(_) => return Ok(None),
                };
                Ok((execution.code == Some(0)).then(|| {
                    String::from_utf8_lossy(&execution.stdout)
                        .trim()
                        .to_string()
                }))
            };
            if let Some(commit) = git(&["rev-parse", "HEAD"])?.filter(|c| !c.is_empty()) {
                conditions.insert("git_commit".to_string(), commit);
                if let Some(status) = git(&["status", "--porcelain"])? {
                    conditions.insert("git_dirty".to_string(), (!status.is_empty()).to_string());
                }
            }
        }
        for (name, argv) in &spec.conditions_from {
            if (self.interrupted)() {
                return Err(RunnerError::Interrupted);
            }
            let execution = Start::from_argv(&to_os(argv.clone()))
                .and_then(|start| self.program.execute(&start, Some(spec.timeout)));
            match execution {
                Err(sequester::Error::Interrupted) => return Err(RunnerError::Interrupted),
                Err(error) => {
                    return Err(RunnerError::SetupFailed(format!(
                        "the command of conditions_from.{name} could not be started: {error}"
                    )))
                }
                Ok(execution) if execution.timed_out || execution.code != Some(0) => {
                    return Err(RunnerError::SetupFailed(format!(
                        "the command of conditions_from.{name} {}",
                        ended(&execution, spec.timeout)
                    )))
                }
                Ok(execution) => {
                    let value = String::from_utf8_lossy(&execution.stdout)
                        .trim()
                        .to_string();
                    conditions.insert(name.clone(), value);
                }
            }
        }
        for (name, path) in &spec.digests {
            if (self.interrupted)() {
                return Err(RunnerError::Interrupted);
            }
            let path = match &self.spec_dir {
                Some(dir) => dir.join(path),
                None => std::path::PathBuf::from(path),
            };
            let mut file = File::open(&path).map_err(|error| {
                RunnerError::SetupFailed(format!(
                    "digests.{name}: {} cannot be read ({error})",
                    path.display()
                ))
            })?;
            let digest = sha256_reader(&mut file).map_err(|error| {
                RunnerError::SetupFailed(format!(
                    "digests.{name}: {} cannot be read ({error})",
                    path.display()
                ))
            })?;
            conditions.insert(format!("{name}_sha256"), digest);
        }
        if let Some(argv) = spec.setup() {
            if (self.interrupted)() {
                return Err(RunnerError::Interrupted);
            }
            let start = Start::from_argv(&to_os(argv)).map_err(|error| {
                RunnerError::SetupFailed(format!("the setup could not be started: {error}"))
            })?;
            let start = with_env(start, &spec.setup_env());
            match self.program.execute(&start, Some(spec.timeout)) {
                Err(sequester::Error::Interrupted) => return Err(RunnerError::Interrupted),
                Err(error) => {
                    return Err(RunnerError::SetupFailed(format!(
                        "the setup could not be started: {error}"
                    )))
                }
                Ok(execution) if execution.timed_out || execution.code != Some(0) => {
                    return Err(RunnerError::SetupFailed(format!(
                        "the setup {}",
                        ended(&execution, spec.timeout)
                    )))
                }
                Ok(_) => {}
            }
        }
        Ok(Shared { conditions })
    }

    /// One attempt with the spec's untimed steps around it (ADR yufv): its `prepare`, which must
    /// succeed for the command to run, then the attempt, then its `cleanup`, whatever came of it.
    fn go_steps(
        &self,
        spec: &Spec,
        plan: &mut CellPlan,
        shared: Option<&Bring>,
    ) -> Result<Attempt, RunnerError> {
        if (self.interrupted)() {
            return Err(RunnerError::Interrupted);
        }
        let prepared = match plan.prepare.as_deref() {
            Some(prepare) => self.step("prepare", prepare, &plan.env, spec.timeout)?,
            None => None,
        };
        let mut run_result = match prepared {
            Some(reason) => Ok(Attempt::not_run(reason, vec![])),
            None => self.go(spec, plan, shared),
        };
        if let Some(cleanup) = plan.cleanup.as_deref() {
            match self.step("cleanup", cleanup, &plan.env, spec.timeout) {
                Ok(Some(reason)) => {
                    if let Ok(attempt) = &mut run_result {
                        attempt.outcome = match std::mem::replace(&mut attempt.outcome, Ok(None)) {
                            Ok(_) => Err(reason),
                            Err(earlier) => Err(format!("{earlier}; {reason}")),
                        };
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    if run_result.is_ok() {
                        return Err(error);
                    }
                }
            }
        }
        run_result
    }

    /// Runs an untimed step and says why it failed, or `None` when it succeeded. Only an
    /// interruption stops the spec.
    fn step(
        &self,
        what: &str,
        argv: &[OsString],
        env: &[(String, String)],
        limit: Duration,
    ) -> Result<Option<String>, RunnerError> {
        let executed = Start::from_argv(argv)
            .map(|start| with_env(start, env))
            .and_then(|start| self.program.execute(&start, Some(limit)));
        Ok(match executed {
            Err(sequester::Error::Interrupted) => return Err(RunnerError::Interrupted),
            Err(error) => Some(format!("the {what} could not be started: {error}")),
            Ok(execution) if execution.timed_out || execution.code != Some(0) => {
                Some(format!("the {what} {}", ended(&execution, limit)))
            }
            Ok(_) => None,
        })
    }

    /// One attempt: the predictors, then the run. With a run lifetime the service is started before
    /// the command and stopped after the request, and its peak memory is read as it stops.
    fn go(
        &self,
        spec: &Spec,
        plan: &mut CellPlan,
        shared: Option<&Bring>,
    ) -> Result<Attempt, RunnerError> {
        if (self.interrupted)() {
            return Err(RunnerError::Interrupted);
        }
        let predictions = self.predict(spec, plan)?;
        match shared {
            Some(Bring::Down { reason, .. }) => {
                return Ok(Attempt::not_run(reason.clone(), predictions))
            }
            Some(_) => return self.attempt(spec, plan, None, predictions),
            None => {}
        }
        match self.bring_up(spec, plan)? {
            Bring::NoService => self.attempt(spec, plan, None, predictions),
            Bring::Down {
                reason,
                mut service,
            } => {
                let mut attempt = Attempt::not_run(reason, predictions);
                attempt.service = Some(stop(service.as_mut())?);
                Ok(attempt)
            }
            Bring::Up(mut up) => {
                let attempt = self.attempt(spec, plan, Some(up.ready_after), predictions);
                // On an error the service is stopped when `up` is dropped.
                let mut attempt = attempt?;
                attempt.service = Some(stop(up.service.as_mut())?);
                Ok(attempt)
            }
        }
    }

    /// Runs each predictor of the spec, and reads its number. A predictor that fails gives the
    /// reason instead; only an interruption stops the spec.
    fn predict(
        &self,
        spec: &Spec,
        plan: &CellPlan,
    ) -> Result<Vec<Result<f64, String>>, RunnerError> {
        let mut numbers = Vec::new();
        for (prediction, (_, argv, _)) in spec.predictions.iter().zip(&plan.predictions) {
            let name = &prediction.name;
            let executed = Start::from_argv(argv)
                .and_then(|start| self.program.execute(&start, Some(spec.timeout)));
            let number = match executed {
                Err(sequester::Error::Interrupted) => return Err(RunnerError::Interrupted),
                Err(error) => Err(format!(
                    "the predictor of '{name}' could not be started: {error}"
                )),
                Ok(execution) if execution.timed_out => Err(format!(
                    "the predictor of '{name}' was stopped after its time limit of {}",
                    describe_timeout(spec.timeout)
                )),
                Ok(execution) if execution.code != Some(0) => Err(match execution.code {
                    Some(code) => format!("the predictor of '{name}' exited with code {code}"),
                    None => format!("the predictor of '{name}' was killed by a signal"),
                }),
                Ok(execution) => read_prediction(prediction, &execution.stdout),
            };
            numbers.push(number);
        }
        Ok(numbers)
    }

    /// Starts the spec's service for the cell and waits until its `ready` URL answers 2xx.
    fn bring_up(&self, spec: &Spec, plan: &CellPlan) -> Result<Bring, RunnerError> {
        let (Some(service), Some(argv)) = (&spec.service, plan.service_command.as_deref()) else {
            return Ok(Bring::NoService);
        };
        let ready = Request::get(&service.ready);
        let start = Start::from_argv(argv).map_err(RunnerError::ServiceNotStarted)?;
        let since = Instant::now();
        let mut running = self
            .program
            .start(&start)
            .map_err(RunnerError::ServiceNotStarted)?;
        // Ready when the `ready` URL answers 2xx. A request waits no longer than the time left.
        let mut probe = |within: Duration| {
            matches!(
                self.http.probe(&ready, within.min(READY_REQUEST_LIMIT)),
                Ok(reply) if (200..300).contains(&reply.status)
            )
        };
        let readiness = wait_ready(
            running.as_mut(),
            &mut probe,
            since,
            service.ready_timeout,
            self.poll,
            self.interrupted,
        )
        .map_err(|error| match error {
            sequester::Error::Interrupted => RunnerError::Interrupted,
            other => RunnerError::ServiceNotStarted(other),
        })?;
        Ok(match readiness {
            Readiness::Ready { after } => Bring::Up(Up {
                service: running,
                ready_after: after,
            }),
            Readiness::Exited { code } => Bring::Down {
                reason: match code {
                    Some(code) => {
                        format!("the service exited with code {code} before it was ready")
                    }
                    None => "the service was killed before it was ready".to_string(),
                },
                service: running,
            },
            Readiness::NotReady => Bring::Down {
                reason: format!(
                    "the service was not ready after {}",
                    describe_timeout(service.ready_timeout)
                ),
                service: running,
            },
        })
    }

    /// Runs the command, if the spec has one, and sends the request after it passes.
    fn attempt(
        &self,
        spec: &Spec,
        plan: &mut CellPlan,
        service_ready: Option<Duration>,
        predictions: Vec<Result<f64, String>>,
    ) -> Result<Attempt, RunnerError> {
        let mut attempt = Attempt {
            elapsed: None,
            peak_memory: None,
            tree_peak_footprint: None,
            service_ready,
            service: None,
            http: None,
            outcome: Ok(None),
            predictions,
            copies: None,
            recorded_at_ms: None,
        };
        match (plan.argv.as_deref(), plan.copies) {
            (Some(argv), Some(copies)) => {
                let (wall, outcome, copied) = self.copies(spec, argv, copies, &plan.env)?;
                attempt.elapsed = Some(wall);
                attempt.outcome = outcome;
                attempt.copies = Some(copied);
            }
            (Some(argv), None) => {
                let execution = Start::from_argv(argv)
                    .map(|start| for_output(spec, with_env(start, &plan.env)))
                    .and_then(|start| self.program.execute(&start, Some(spec.timeout)))
                    .map_err(started)?;
                attempt.elapsed = Some(execution.elapsed);
                attempt.peak_memory = execution.peak_memory;
                attempt.tree_peak_footprint = execution.tree_peak_footprint;
                attempt.outcome = read_execution(spec, &execution).map(Some);
            }
            (None, _) => {}
        }
        if attempt.outcome.is_ok() {
            if let Some(request) = plan.request() {
                if (self.interrupted)() {
                    return Err(RunnerError::Interrupted);
                }
                attempt.outcome = match request {
                    Err(reason) => Err(reason.to_string()),
                    Ok(request) => {
                        match self
                            .http
                            .send_interruptible(request, spec.timeout, self.interrupted)
                        {
                            Ok(reply) if (200..300).contains(&reply.status) => {
                                attempt.http = Some(reply);
                                attempt.outcome
                            }
                            Ok(reply) => Err(format!("HTTP status {}", reply.status)),
                            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                                return Err(RunnerError::Interrupted);
                            }
                            Err(error) => Err(format!("the HTTP request failed: {error}")),
                        }
                    }
                };
            }
        }
        Ok(attempt)
    }

    /// Starts `copies` copies of the command, each on a thread of its own, waits until every copy
    /// has reached the rendezvous gate, releases them together, and waits until every one has ended
    /// or been stopped at the spec's time limit (ADR dz8c). A copy that cannot be started stops the
    /// spec, as a command does; an interruption stops it too.
    fn copies(
        &self,
        spec: &Spec,
        argv: &[OsString],
        copies: u32,
        env: &[(String, String)],
    ) -> Result<Copies, RunnerError> {
        let gate = Gate::new(copies as usize);
        let program = self.program;
        let limit = spec.timeout;
        let (released, ended) = thread::scope(|scope| {
            let mut copies_running = Vec::new();
            for _ in 0..copies {
                let spawned = thread::Builder::new().spawn_scoped(scope, || {
                    let start =
                        Start::from_argv(argv).map(|start| for_output(spec, with_env(start, env)));
                    if !gate.arrive_and_wait() {
                        return None;
                    }
                    let execution = start.and_then(|start| program.execute(&start, Some(limit)));
                    Some((execution, Instant::now()))
                });
                match spawned {
                    Ok(copy) => copies_running.push(copy),
                    Err(error) => {
                        gate.open(false);
                        return Err(RunnerError::NotStarted(sequester::Error::Machine(error)));
                    }
                }
            }
            gate.wait_all_arrived();
            let released = Instant::now();
            gate.open(true);
            let ended: Vec<(Result<Execution, sequester::Error>, Instant)> = copies_running
                .into_iter()
                .map(|copy| match copy.join() {
                    Ok(ended) => ended.expect("an opened gate runs every copy"),
                    Err(panic) => std::panic::resume_unwind(panic),
                })
                .collect();
            Ok((released, ended))
        })?;
        let mut executions = Vec::new();
        let mut not_started = None;
        let mut last = released;
        for (execution, at) in ended {
            last = last.max(at);
            match execution {
                Ok(execution) => executions.push(execution),
                Err(sequester::Error::Interrupted) => return Err(RunnerError::Interrupted),
                Err(error) => not_started = not_started.or(Some(error)),
            }
        }
        if let Some(error) = not_started {
            return Err(started(error));
        }
        Ok(combine(
            spec,
            &executions,
            last.saturating_duration_since(released),
        ))
    }

    fn run_data(
        &self,
        spec: &Spec,
        plan: &CellPlan,
        attempt: Attempt,
    ) -> Result<RunData, RunnerError> {
        let passed = attempt.reason().is_none();
        let recorded_at_ms = attempt.recorded_at_ms;
        let mut conditions = Conditions::new();
        let mut observations = Vec::new();
        if let Ok(Some(output)) = attempt.outcome {
            conditions.extend(output.conditions);
            observations.extend(output.observations);
        }
        let copied = attempt.copies.unwrap_or_default();
        observations.extend(copied.combined);
        conditions.extend(self.machine.clone());
        conditions.extend(plan.conditions.clone());
        if let Some(line) = &plan.command_line {
            conditions.insert("command".to_string(), line.clone());
        }
        if let Some(line) = &plan.service_line {
            conditions.insert("service".to_string(), line.clone());
        }
        if let Some(path) = &plan.body_file {
            conditions.insert(HTTP_BODY_FILE.to_string(), path.clone());
        }
        for (condition_key, _, line) in &plan.predictions {
            conditions.insert(condition_key.clone(), line.clone());
        }
        conditions.insert("spec_sha256".to_string(), self.spec_sha256.clone());
        conditions.insert("spec_version".to_string(), VERSION.to_string());
        if let Some(elapsed) = attempt.elapsed {
            observations.push(number(WALL_TIME, elapsed.as_secs_f64() * 1000.0, MS));
        }
        observations.push(Observation {
            name: COMPLETED.to_string(),
            value: Value::Flag(passed),
        });
        observations.extend(copied.own);
        if let Some(bytes) = attempt.peak_memory {
            observations.push(number(PEAK_MEMORY, mib(bytes), MIB));
        }
        if let Some(bytes) = attempt.tree_peak_footprint {
            observations.push(number(TREE_PEAK_FOOTPRINT, mib(bytes), MIB));
        }
        if let Some(ready) = attempt.service_ready {
            observations.push(number(SERVICE_READY, ready.as_secs_f64() * 1000.0, MS));
        }
        if let Some(service) = attempt.service {
            if let Some(bytes) = service.peak_memory {
                observations.push(number(SERVICE_PEAK_MEMORY, mib(bytes), MIB));
            }
            if let Some(bytes) = service.peak_footprint {
                observations.push(number(SERVICE_PEAK_FOOTPRINT, mib(bytes), MIB));
            }
        }
        if let Some(reply) = attempt.http {
            observations.push(number(
                HTTP_FIRST_BYTE,
                reply.first_byte.as_secs_f64() * 1000.0,
                MS,
            ));
            observations.push(number(HTTP_TOTAL, reply.total.as_secs_f64() * 1000.0, MS));
        }
        let paired = pair(spec, &attempt.predictions, &observations)?;
        observations.extend(paired);
        Ok(RunData {
            measurement: spec.measurement.clone(),
            group: plan.group.clone(),
            recorded_at_ms: recorded_at_ms.unwrap_or_else(|| (self.clock)()),
            conditions,
            observations,
            raw: None,
        })
    }
}

/// Two-phase rendezvous gate for `copies` workers: every worker signals arrival before the
/// coordinator timestamps release and opens the gate, or aborts cleanly if spawning failed.
struct GateState {
    arrived: usize,
    open: Option<bool>,
}

struct Gate {
    expected: usize,
    state: Mutex<GateState>,
    condvar: Condvar,
}

impl Gate {
    fn new(expected: usize) -> Self {
        Self {
            expected,
            state: Mutex::new(GateState {
                arrived: 0,
                open: None,
            }),
            condvar: Condvar::new(),
        }
    }

    /// Signals that this worker is ready and waits until the gate opens, returning whether to run.
    fn arrive_and_wait(&self) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.arrived += 1;
        if state.arrived == self.expected {
            self.condvar.notify_all();
        }
        let state = self
            .condvar
            .wait_while(state, |state| state.open.is_none())
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.open.unwrap_or(false)
    }

    /// Waits until all `expected` workers have arrived at the gate.
    fn wait_all_arrived(&self) {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        drop(
            self.condvar
                .wait_while(state, |state| state.arrived < self.expected)
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
    }

    fn open(&self, run: bool) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.open = Some(run);
        self.condvar.notify_all();
    }
}

/// What the runner records of the copies of one run, whether it passed or not.
#[derive(Default)]
struct Copied {
    /// The combined numbers of the copies' outputs, recorded where a command's output is.
    combined: Vec<Observation>,
    /// `copy_time_median`, `copy_time_max` and `copies_passed`.
    own: Vec<Observation>,
}

/// What the copies of one run came to: the time from their release until the last one ended,
/// `Ok(None)` when every copy passed or else the reason of each copy that did not, and what the
/// runner records of them.
type Copies = (Duration, Result<Option<Printed>, String>, Copied);

/// Reads each copy as a command is read, and combines what they gave into one run (ADR dz8c).
fn combine(spec: &Spec, executions: &[Execution], wall: Duration) -> Copies {
    let count = executions.len();
    let mut passing = Vec::new();
    let mut reasons = Vec::new();
    for (index, execution) in executions.iter().enumerate() {
        match read_execution(spec, execution) {
            Ok(printed) => passing.push(printed.observations),
            Err(reason) => reasons.push(format!("copy {} of {count}: {reason}", index + 1)),
        }
    }
    let mut own = Vec::new();
    let times: Vec<f64> = executions.iter().map(|e| millis(e.elapsed)).collect();
    if let Some(times) = spread(&times) {
        own.push(number(COPY_TIME_MEDIAN, times.median, MS));
        own.push(number(COPY_TIME_MAX, times.max, MS));
    }
    own.push(Observation {
        name: COPIES_PASSED.to_string(),
        value: Value::Number {
            value: passing.len() as f64,
            unit: COPIES_UNIT.to_string(),
            better: Direction::HigherIsBetter,
        },
    });
    let outcome = if reasons.is_empty() {
        Ok(None)
    } else {
        Err(reasons.join("; "))
    };
    let copied = Copied {
        combined: combined_numbers(&passing),
        own,
    };
    (wall, outcome, copied)
}

/// For each number observation that every passing copy gave, in one unit and with one direction,
/// one observation per row of [`COMBINED`], in the order the first passing copy gave them. A number
/// that some copies left out, or gave in another unit or direction, and every flag, text and
/// prediction, are left out, so a run never mixes what the copies measured differently.
fn combined_numbers(passing: &[Vec<Observation>]) -> Vec<Observation> {
    let Some(first) = passing.first() else {
        return Vec::new();
    };
    let mut combined = Vec::new();
    let mut seen = HashSet::new();
    for observation in first {
        if !seen.insert(observation.name.as_str()) {
            continue;
        }
        let Value::Number { unit, better, .. } = &observation.value else {
            continue;
        };
        let values: Option<Vec<f64>> = passing
            .iter()
            .map(|copy| {
                copy.iter()
                    .find(|o| o.name == observation.name)
                    .and_then(|o| match &o.value {
                        Value::Number {
                            value,
                            unit: other_unit,
                            better: other_better,
                        } if other_unit == unit && other_better == better => Some(*value),
                        _ => None,
                    })
            })
            .collect();
        let Some(values) = values else { continue };
        for row in COMBINED {
            combined.push(Observation {
                name: format!("{}{}", observation.name, row.suffix),
                value: Value::Number {
                    value: (row.combine)(&values),
                    unit: unit.clone(),
                    better: *better,
                },
            });
        }
    }
    combined
}

/// Reads what a command that ended gave: it passes when it exited 0 in time and printed a run, or,
/// with `[[observe]]`, JSON in which every pointer found a value of its kind. Otherwise the reason.
fn read_execution(spec: &Spec, execution: &Execution) -> Result<Printed, String> {
    if execution.timed_out {
        return Err(format!(
            "stopped after its time limit of {}",
            describe_timeout(spec.timeout)
        ));
    }
    match execution.code {
        Some(0) => {}
        Some(code) => return Err(format!("exit code {code}")),
        None => return Err("killed by a signal".to_string()),
    }
    read_output(spec, &execution.stdout, 0)
}

/// Reads one output: a run, or, with `[[observe]]`, a JSON document in which every pointer finds a
/// value of its kind. `now_ms` is its time unless it is a run that gives its own.
fn read_output(spec: &Spec, stdout: &[u8], now_ms: i64) -> Result<Printed, String> {
    if !spec.reads_output() {
        return Ok(Printed {
            conditions: Conditions::new(),
            observations: Vec::new(),
            recorded_at_ms: now_ms,
        });
    }
    if !spec.observe.is_empty() {
        return spec
            .read_observations(stdout)
            .map(|observations| Printed {
                conditions: Conditions::new(),
                observations,
                recorded_at_ms: now_ms,
            })
            .map_err(|error| error.to_string());
    }
    let data =
        read_run(stdout, now_ms).map_err(|error| format!("its output is not a run: {error}"))?;
    data.validate()
        .map_err(|error| format!("its output is not a valid run: {error}"))?;
    if let Some(reason) = data
        .observations
        .iter()
        .find_map(|o| reserved(spec, &o.name))
    {
        return Err(reason);
    }
    Ok(Printed {
        conditions: data.conditions,
        observations: data.observations,
        recorded_at_ms: data.recorded_at_ms,
    })
}

/// The error of a command that could not be run to its end.
/// A start of the spec's command, whose standard output is discarded when the spec does not read
/// it (ADR dz8c).
fn for_output(spec: &Spec, start: Start) -> Start {
    if spec.reads_output() {
        start
    } else {
        start.stdout(sequester::Stdout::Discard)
    }
}

/// A start with the spec's variables (ADR yufv).
fn with_env(start: Start, env: &[(String, String)]) -> Start {
    env.iter()
        .fold(start, |start, (name, value)| start.env(name, value))
}

/// How a command that did not succeed ended, for a reason: its time limit, its exit code, or a signal.
fn ended(execution: &Execution, limit: Duration) -> String {
    if execution.timed_out {
        format!(
            "was stopped after its time limit of {}",
            describe_timeout(limit)
        )
    } else {
        match execution.code {
            Some(code) => format!("exited with code {code}"),
            None => "was killed by a signal".to_string(),
        }
    }
}

fn started(error: sequester::Error) -> RunnerError {
    match error {
        sequester::Error::Interrupted => RunnerError::Interrupted,
        other => RunnerError::NotStarted(other),
    }
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// Stops a service and gives what it used.
fn stop(service: &mut dyn Service) -> Result<Stopped, RunnerError> {
    service.stop().map_err(RunnerError::ServiceNotStarted)
}

/// The request with its body's bytes: the text of `body`, or the contents of `body_file`, read
/// now. A file that cannot be read, or is larger than [`MAX_BODY_FILE`], gives the reason instead.
fn with_bytes(request: &CellRequest) -> Result<Request, String> {
    let body = match &request.body {
        None => None,
        Some(body) => Some(Body {
            content_type: body.content_type.clone(),
            bytes: match &body.source {
                BodySource::Text(text) => text.as_bytes().to_vec(),
                BodySource::File(path) => read_body_file(path)?,
            },
        }),
    };
    Ok(Request {
        method: request.method,
        url: request.url.clone(),
        body,
    })
}

/// Reads a body file, relative to the current folder, up to [`MAX_BODY_FILE`] bytes.
fn read_body_file(path: &str) -> Result<Vec<u8>, String> {
    let file = File::open(path)
        .map_err(|error| format!("the body file '{path}' could not be read: {error}"))?;
    let mut bytes = Vec::new();
    file.take(MAX_BODY_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("the body file '{path}' could not be read: {error}"))?;
    if bytes.len() as u64 > MAX_BODY_FILE {
        return Err(format!(
            "the body file '{path}' is larger than the limit of {} MiB",
            MAX_BODY_FILE / 1_048_576
        ));
    }
    Ok(bytes)
}

/// Reads a predictor's number from its output: JSON, with a number at the prediction's pointer.
fn read_prediction(prediction: &PredictionSpec, stdout: &[u8]) -> Result<f64, String> {
    let name = &prediction.name;
    let output: serde_json::Value = serde_json::from_slice(stdout)
        .map_err(|error| format!("the predictor of '{name}' printed no JSON: {error}"))?;
    output
        .pointer(&prediction.value)
        .and_then(serde_json::Value::as_f64)
        .ok_or_else(|| {
            format!(
                "the output of the predictor of '{name}' has no number at '{}'",
                prediction.value
            )
        })
}

/// Pairs each prediction that has a number with the run's value of its `of`, in the unit of `of`. A
/// prediction whose `of` the run did not record is left out. An `of` that is not a number, or whose
/// unit the prediction does not convert to, is an error of the spec.
fn pair(
    spec: &Spec,
    predictions: &[Result<f64, String>],
    observations: &[Observation],
) -> Result<Vec<Observation>, RunnerError> {
    let mut paired = Vec::new();
    for (prediction, number) in spec.predictions.iter().zip(predictions) {
        let Ok(predicted) = number else { continue };
        let Some(measured) = observations.iter().find(|o| o.name == prediction.of) else {
            continue;
        };
        let Value::Number { value, unit, .. } = &measured.value else {
            return Err(RunnerError::Spec(SpecError::Invalid(format!(
                "prediction '{}': of '{}' is not a number in the command's output",
                prediction.name, prediction.of
            ))));
        };
        check_units(prediction, unit)?;
        let predicted =
            convert(*predicted, &prediction.unit, unit).expect("units that convert give a number");
        paired.push(Observation {
            name: prediction.name.clone(),
            value: Value::Predicted {
                predicted,
                measured: *value,
                unit: unit.clone(),
            },
        });
    }
    Ok(paired)
}

fn to_os(words: Vec<String>) -> Vec<OsString> {
    words.into_iter().map(OsString::from).collect()
}

fn mib(bytes: u64) -> f64 {
    convert(bytes as f64, BYTES, MIB).expect("bytes convert to MiB")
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

/// Why the command's output may not use a name, or `None` when it may: the runner records it, a
/// prediction has it, or, with copies, a name the runner would combine it into is the runner's own
/// or is not a valid name.
fn reserved(spec: &Spec, name: &str) -> Option<String> {
    if is_runner_name(name) || spec.predictions.iter().any(|p| p.name == name) {
        return Some(format!(
            "its output uses the name '{name}', which the runner records"
        ));
    }
    if !spec.has_copies() {
        return None;
    }
    COMBINED.iter().find_map(|row| {
        let combined = format!("{name}{}", row.suffix);
        if is_runner_name(&combined) {
            Some(format!(
                "its output uses the name '{name}', whose {combined} the runner records"
            ))
        } else if check_name(&combined).is_err() {
            Some(format!(
                "its output uses the name '{name}', too long for {combined} to be a name"
            ))
        } else {
            None
        }
    })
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
    use std::cell::Cell as StdCell;
    use std::collections::{BTreeMap, VecDeque};
    use std::sync::{Arc, Mutex};

    use ledgerbook::store::Filter;
    use ledgerbook_testkit::InMemoryStore;
    use sequester::{Execution, Reading, ServiceState};

    use super::*;

    /// A program that answers from a script, one reply per start, and records what it was asked.
    #[derive(Clone)]
    enum Reply {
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
    enum Svc {
        Up,
        /// It has already exited with this code when it is first asked.
        Exits(Option<i32>),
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
    const SERVICE_BYTES: u64 = 3 * 1_048_576;

    /// The peak footprint a fake service reports when it is stopped, unless it gives none: 5 MiB.
    const FOOTPRINT_BYTES: u64 = 5 * 1_048_576;

    /// A service that logs its own stop, so the order of starts, runs and stops can be checked.
    struct FakeService {
        exit: Option<Option<i32>>,
        exit_after: Option<(usize, Option<i32>)>,
        state_checks: usize,
        events: Arc<Mutex<Vec<String>>>,
        stopped: bool,
        /// Its memory cannot be read when it is stopped.
        unreadable: bool,
        /// Its footprint, as the port gives it.
        footprint: Option<u64>,
        /// Its peak memory, as the port gives it.
        peak_memory: Option<u64>,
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
            Ok(Vec::new())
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
    struct Scripted {
        /// The tree footprint every command reports, when a test gives one (ADR 23x5).
        tree_footprint: Option<u64>,
        replies: Mutex<VecDeque<Reply>>,
        calls: Mutex<Vec<(Vec<String>, Option<Duration>)>>,
        services: Mutex<VecDeque<Svc>>,
        /// The replies of each predictor, by its program. A predictor with no reply left prints
        /// `{"total": 2}`.
        predictors: Mutex<BTreeMap<String, VecDeque<Reply>>>,
        /// "start <command>", "predict <program>", "run" and "stop", in the order they happened.
        events: Arc<Mutex<Vec<String>>>,
        /// The variables each executed program was given, in order.
        envs: Mutex<Vec<Vec<(String, String)>>>,
        /// Where each executed program's standard output was sent, in order.
        stdouts: Mutex<Vec<sequester::Stdout>>,
    }

    impl Scripted {
        fn with(replies: Vec<Reply>) -> Self {
            Scripted {
                replies: Mutex::new(replies.into()),
                ..Scripted::default()
            }
        }

        fn with_tree_footprint(mut self, bytes: u64) -> Self {
            self.tree_footprint = Some(bytes);
            self
        }

        fn with_services(self, services: Vec<Svc>) -> Self {
            *self.services.lock().unwrap() = services.into();
            self
        }

        fn events(&self) -> Vec<String> {
            self.events.lock().unwrap().clone()
        }

        fn with_tree(&self, mut execution: Execution) -> Execution {
            execution.tree_peak_footprint = self.tree_footprint;
            execution
        }

        fn with_predictor(self, program: &str, replies: Vec<Reply>) -> Self {
            self.predictors
                .lock()
                .unwrap()
                .insert(program.to_string(), replies.into());
            self
        }

        fn reply(reply: Reply) -> Result<Execution, sequester::Error> {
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
    fn words(start: &Start) -> Vec<String> {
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
                    Svc::Exits(code) => Some(code),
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
        fn send(&self, request: &Request, _: Duration) -> io::Result<HttpReply> {
            panic!("no request was expected, got one for {}", request.url)
        }
    }

    /// An HTTP port that answers with one status and fixed times.
    struct FixedHttp(u16);

    impl HttpClient for FixedHttp {
        fn send(&self, _: &Request, _: Duration) -> io::Result<HttpReply> {
            Ok(HttpReply {
                status: self.0,
                first_byte: Duration::from_millis(3),
                total: Duration::from_millis(5),
            })
        }
    }

    fn runner_with<'a>(program: &'a (dyn Program + Sync), http: &'a dyn HttpClient) -> Runner<'a> {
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

    fn runner(program: &(dyn Program + Sync)) -> Runner<'_> {
        runner_with(program, &NoHttp)
    }

    fn run_all(
        spec: &Spec,
        program: &(dyn Program + Sync),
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
        assert_eq!(program.calls.lock().unwrap().len(), 6);
        assert_eq!(recorded.len(), 4);
        assert_eq!(store.list(&Filter::default()).unwrap().len(), 4);
        assert!(recorded.iter().all(|run| run.completed));
        assert_eq!(
            recorded.iter().map(|run| run.cell).collect::<Vec<_>>(),
            [1, 1, 2, 2]
        );
    }

    #[test]
    fn only_the_named_cell_runs_and_it_keeps_its_grid_position() {
        let parsed = spec("");
        let group = parsed
            .group_for(&parsed.cells().unwrap()[1])
            .unwrap()
            .unwrap();
        let program = Scripted::with(vec![ok(OUTPUT), ok(OUTPUT), ok(OUTPUT)]);
        let mut store = InMemoryStore::default();
        let recorded = runner(&program)
            .run_cells(&parsed, &[group], &mut store, &mut |_| {})
            .unwrap();
        assert_eq!(
            program.calls.lock().unwrap().len(),
            3,
            "one warm-up, two repeats"
        );
        assert_eq!(
            recorded.iter().map(|run| run.cell).collect::<Vec<_>>(),
            [2, 2]
        );
        assert_eq!(store.list(&Filter::default()).unwrap().len(), 2);
    }

    #[test]
    fn a_name_no_cell_has_runs_nothing() {
        let program = Scripted::with(vec![]);
        let mut store = InMemoryStore::default();
        let refused =
            runner(&program).run_cells(&spec(""), &["nope".to_string()], &mut store, &mut |_| {});
        assert!(matches!(
            refused,
            Err(RunnerError::Spec(SpecError::NoSuchCell(..)))
        ));
        assert!(program.calls.lock().unwrap().is_empty());
        assert!(store.list(&Filter::default()).unwrap().is_empty());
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
            .lock()
            .unwrap()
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
        assert_eq!(
            names,
            ["prompt_ms", "wall_time", "completed", "peak_memory"]
        );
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
    fn a_failed_run_is_recorded_as_not_completed_with_its_time() {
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
        assert!(!recorded[0].completed);
        let run = store.get(recorded[0].id).unwrap();
        let names: Vec<&str> = run
            .data
            .observations
            .iter()
            .map(|o| o.name.as_str())
            .collect();
        assert_eq!(names, ["wall_time", "completed", "peak_memory"]);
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
        assert!(!recorded[0].completed);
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
        assert!(!recorded[0].completed);
        assert_eq!(messages.len(), 6);
        assert!(messages[1].contains("not completed"), "{messages:?}");
    }

    #[test]
    fn output_that_uses_a_runner_name_is_a_failure() {
        let clash = r#"{"measurement":"x","observations":[{"name":"completed","kind":"flag","value":true}]}"#;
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
        assert!(!recorded[0].completed);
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
        assert!(program.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn the_time_limit_is_described_in_its_own_unit() {
        assert_eq!(describe_timeout(Duration::from_secs(600)), "10 min");
        assert_eq!(describe_timeout(Duration::from_secs(7200)), "2 h");
        assert_eq!(describe_timeout(Duration::from_millis(1500)), "1500 ms");
    }

    fn http_spec() -> Spec {
        spec("http = { url = \"http://example.test/ready\" }")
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
        assert!(recorded.iter().all(|run| run.completed));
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
        assert!(recorded.iter().all(|run| !run.completed));
        let run = store.get(recorded[0].id).unwrap();
        assert!(run.data.observations.iter().all(|o| o.name != "http_total"));
    }

    #[test]
    fn a_request_is_made_only_after_a_command_that_passes() {
        struct Counting(std::cell::Cell<u32>);
        impl HttpClient for Counting {
            fn send(&self, _: &Request, _: Duration) -> io::Result<HttpReply> {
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

    // ---- services (ADR 23x5) ----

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
        fn send(&self, _: &Request, _: Duration) -> io::Result<HttpReply> {
            Err(io::Error::from(io::ErrorKind::ConnectionRefused))
        }
    }

    /// An HTTP port that refuses the first `n` requests and then answers 200.
    struct ReadyAfter(StdCell<u32>);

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
        assert!(recorded.iter().all(|run| run.completed));
    }

    #[test]
    fn lines_with_a_cell_service_are_kept_after_it_stops_with_its_peak_memory() {
        let text = format!(
            "spec = 1\nmeasurement = \"cases\"\ncommand = [\"run-cases\", \"{{model}}\"]\ntimeout = \"10m\"\nrepeat = 2\noutput = \"lines\"\ngroup = \"g\"\n[grid]\nmodel = [\"a\"]\n{SERVICE}lifetime = \"cell\"\n"
        );
        let program = Scripted {
            replies: Mutex::new(vec![ok(OUTPUT), ok(OUTPUT)].into()),
            ..Scripted::default()
        };
        let mut store = InMemoryStore::default();
        let recorded = runner_with(&program, &FixedHttp(200))
            .run(
                &Spec::parse(&text).expect("a valid spec"),
                &mut store,
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(recorded.len(), 2);
        assert!(recorded.iter().all(|run| run.completed));
        // The service is started once for the cell, and stopped after its command's runs.
        assert_eq!(program.events(), ["start srv a", "run", "run", "stop"]);
        for run in &recorded {
            assert!(
                observation(&store, run.id, SERVICE_PEAK_MEMORY).is_some(),
                "a line run recorded while its service was up has no peak memory"
            );
        }
    }

    #[test]
    fn a_service_that_is_never_ready_makes_not_completed_runs_without_running_the_command() {
        let program = Scripted::default();
        let text = format!("{SERVICE}lifetime = \"cell\"\n").replace("5m", "1ms");
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(&spec(&text), &program, &NeverReady, &mut store).unwrap();
        assert_eq!(recorded.len(), 4);
        assert!(recorded.iter().all(|run| !run.completed));
        assert!(
            !program.events().contains(&"run".to_string()),
            "{:?}",
            program.events()
        );
        assert_eq!(
            names(&store, recorded[0].id),
            ["completed", "service_peak_memory", "service_peak_footprint"]
        );
        // The service of each cell was started and stopped, and the spec went on to the next cell.
        assert_eq!(
            program.events(),
            ["start srv a", "stop", "start srv b", "stop"]
        );
    }

    #[test]
    fn a_service_that_exits_before_it_is_ready_makes_not_completed_runs_with_the_reason() {
        let program = Scripted::default().with_services(vec![Svc::Exits(Some(3)), Svc::Up]);
        let mut messages = Vec::new();
        let mut store = InMemoryStore::default();
        let program = Scripted {
            replies: Mutex::new(vec![ok(OUTPUT), ok(OUTPUT), ok(OUTPUT)].into()),
            ..program
        };
        let recorded = runner_with(&program, &FixedHttp(200))
            .run(&spec_with_service("cell"), &mut store, &mut |line| {
                messages.push(line.to_string())
            })
            .unwrap();
        assert!(recorded[..2].iter().all(|run| !run.completed));
        assert!(
            recorded[2..].iter().all(|run| run.completed),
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
    fn an_interruption_keeps_the_completed_runs_of_a_cell_with_their_service_peak() {
        // The warm-up and the first repetition complete; the second repetition is interrupted.
        let program = Scripted::with(vec![ok(OUTPUT), ok(OUTPUT), Reply::Interrupted]);
        let mut store = InMemoryStore::default();
        let error = run_with_http(
            &spec_with_service("cell"),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap_err();
        assert!(matches!(error, RunnerError::Interrupted), "{error:?}");
        let runs = store.list(&Filter::default()).unwrap();
        assert_eq!(runs.len(), 1, "{:?}", program.events());
        assert!(names(&store, runs[0].id).contains(&"service_peak_memory".to_string()));
    }

    #[test]
    fn an_interruption_while_the_service_starts_stops_it() {
        let program = Scripted::default();
        let interrupted = || !program.events().is_empty();
        let mut runner = runner_with(&program, &NeverReady);
        runner.interrupted = &interrupted;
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
        assert!(program.calls.lock().unwrap().is_empty());
    }

    /// Checks the runner's own observations of a run against the table: the same names as the
    /// entries `rule` allows, with their kinds, units and directions.
    fn assert_as_listed(own: Vec<&Observation>, rules: &[CopiesRule]) {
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

    #[test]
    fn the_tree_footprint_of_a_command_is_recorded_when_sequester_gives_it() {
        let program = Scripted::with(six_ok()).with_tree_footprint(5 << 20);
        let mut store = InMemoryStore::default();
        let recorded = run_all(&spec(""), &program, &mut store).unwrap();
        assert_eq!(
            observation(&store, recorded[0].id, "tree_peak_footprint"),
            Some(Value::Number {
                value: 5.0,
                unit: "MiB".into(),
                better: Direction::LowerIsBetter,
            })
        );
    }

    #[test]
    fn the_tree_footprint_is_not_recorded_when_sequester_gives_none() {
        let program = Scripted::with(six_ok());
        let mut store = InMemoryStore::default();
        let recorded = run_all(&spec(""), &program, &mut store).unwrap();
        assert!(!names(&store, recorded[0].id).contains(&"tree_peak_footprint".to_string()));
    }

    #[test]
    fn the_tree_footprint_is_recorded_on_macos_only_in_the_table() {
        let full = spec("");
        let here: Vec<&str> = RECORDED
            .iter()
            .filter(|r| r.name == "tree_peak_footprint")
            .map(|r| r.name)
            .collect();
        assert_eq!(here, ["tree_peak_footprint"]);
        let recorded_here = RECORDED
            .iter()
            .find(|r| r.name == "tree_peak_footprint")
            .unwrap()
            .recorded_by(&full);
        assert_eq!(recorded_here, cfg!(target_os = "macos"));
    }

    #[test]
    fn the_table_of_recorded_observations_equals_what_a_full_run_records() {
        // A run with a service of run lifetime and an http request records every observation that
        // a spec without copies records.
        let text = format!(
            "http = {{ url = \"http://example.test/ready\" }}\n{SERVICE}lifetime = \"run\"\n{PREDICTOR}"
        );
        let program = Scripted::with(six_ok())
            .with_predictor("predict", vec![])
            .with_tree_footprint(5 << 20);
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(&spec(&text), &program, &FixedHttp(200), &mut store).unwrap();
        let run = store.get(recorded[0].id).unwrap();
        // What the command printed is not the runner's.
        let own: Vec<&Observation> = run
            .data
            .observations
            .iter()
            .filter(|o| o.name != "prompt_ms" && o.name != "estimate")
            .collect();
        assert_as_listed(own, &[CopiesRule::Without, CopiesRule::Both]);
    }

    #[test]
    fn the_table_of_recorded_observations_equals_what_a_run_with_copies_records() {
        let program = Scripted::with(vec![ok(OUTPUT), ok(OUTPUT)]);
        let mut store = InMemoryStore::default();
        let recorded = run_all(&copies_spec(2, ""), &program, &mut store).unwrap();
        let run = store.get(recorded[0].id).unwrap();
        // What the copies printed, combined, is not the runner's own.
        let own: Vec<&Observation> = run
            .data
            .observations
            .iter()
            .filter(|o| !o.name.starts_with("prompt_ms_"))
            .collect();
        assert_as_listed(own, &[CopiesRule::With, CopiesRule::Both]);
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

    // ---- predictions, a service's memory and a spec without a command (ADR 23x5) ----

    const PREDICTOR: &str = "[[prediction]]\nname = \"estimate\"\nof = \"service_peak_memory\"\ncommand = [\"predict\", \"{model}\"]\nvalue = \"/total\"\nunit = \"MiB\"\n";

    /// A spec whose service has a run lifetime, with one predictor of the service's memory.
    fn predicted_spec(predictor: &str) -> Spec {
        spec(&format!("{SERVICE}lifetime = \"run\"\n{predictor}"))
    }

    fn observation(store: &InMemoryStore, id: RunId, name: &str) -> Option<Value> {
        let run = store.get(id).unwrap();
        run.data
            .observations
            .iter()
            .find(|o| o.name == name)
            .map(|o| o.value.clone())
    }

    /// An HTTP port that answers 200 and logs each request into the program's events: "ready" for
    /// a GET of the ready URL, and "request METHOD BODY" for the spec's request.
    struct LoggingHttp(Arc<Mutex<Vec<String>>>);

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

    #[test]
    fn a_run_is_its_predictors_its_service_its_command_its_request_its_stop_and_its_record() {
        let text = format!(
            "[http]\nurl = \"http://example.test/v1\"\nmethod = \"POST\"\nbody = '{{{{\"m\": \"{{model}}\"}}}}'\n{SERVICE}lifetime = \"run\"\n{PREDICTOR}"
        );
        let program = Scripted::with(six_ok()).with_predictor("predict", vec![]);
        let http = LoggingHttp(program.events.clone());
        let events = program.events.clone();
        let mut store = InMemoryStore::default();
        runner_with(&program, &http)
            .run(&spec(&text), &mut store, &mut |line| {
                if line.contains("recorded as") {
                    events.lock().unwrap().push("record".to_string());
                }
            })
            .unwrap();
        let events = program.events();
        let warmup = [
            "predict predict",
            "start srv a",
            "ready",
            "run",
            "request Post application/json {\"m\": \"a\"}",
            "stop",
        ];
        assert_eq!(&events[..6], warmup, "{events:?}");
        let mut recorded: Vec<&str> = warmup.to_vec();
        recorded.push("record");
        assert_eq!(&events[6..13], recorded, "{events:?}");
    }

    #[test]
    fn a_prediction_is_paired_with_the_memory_of_the_service() {
        let program = Scripted::with(six_ok()).with_predictor("predict", vec![]);
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(
            &predicted_spec(PREDICTOR),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap();
        assert!(recorded.iter().all(|run| run.completed));
        assert_eq!(
            observation(&store, recorded[0].id, "estimate"),
            Some(Value::Predicted {
                predicted: 2.0,
                measured: 3.0,
                unit: "MiB".into(),
            })
        );
        assert_eq!(
            observation(&store, recorded[0].id, "service_peak_memory"),
            Some(Value::Number {
                value: 3.0,
                unit: "MiB".into(),
                better: Direction::LowerIsBetter,
            })
        );
        let run = store.get(recorded[2].id).unwrap();
        assert_eq!(
            run.data
                .conditions
                .get("prediction.estimate")
                .map(String::as_str),
            Some("predict b"),
            "the predictor is a condition, with the grid values filled in"
        );
    }

    #[test]
    fn a_prediction_is_paired_with_an_observation_the_command_prints() {
        let predictor = PREDICTOR
            .replace("service_peak_memory", "prompt_ms")
            .replace("MiB", "ms");
        let program = Scripted::with(six_ok()).with_predictor(
            "predict",
            (0..6).map(|_| ok(r#"{"total": 9000}"#)).collect(),
        );
        let mut store = InMemoryStore::default();
        let recorded = run_all(&spec(&predictor), &program, &mut store).unwrap();
        assert_eq!(
            observation(&store, recorded[0].id, "estimate"),
            Some(Value::Predicted {
                predicted: 9000.0,
                measured: 8944.0,
                unit: "ms".into(),
            })
        );
    }

    #[test]
    fn a_predicted_number_is_converted_to_the_memory_unit_of_what_it_predicts() {
        let predictor = PREDICTOR.replace("unit = \"MiB\"", "unit = \"GiB\"");
        let program = Scripted::with(six_ok())
            .with_predictor("predict", (0..6).map(|_| ok(r#"{"total": 0.5}"#)).collect());
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(
            &predicted_spec(&predictor),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap();
        assert_eq!(
            observation(&store, recorded[0].id, "estimate"),
            Some(Value::Predicted {
                predicted: 512.0,
                measured: 3.0,
                unit: "MiB".into(),
            })
        );
    }

    #[test]
    fn a_predictor_that_fails_fails_the_run_which_is_recorded_without_that_prediction() {
        let failures = [
            Reply::NotStarted,
            Reply::Finished {
                stdout: r#"{"total": 2}"#,
                code: Some(4),
                timed_out: false,
            },
            Reply::Finished {
                stdout: "",
                code: None,
                timed_out: true,
            },
            ok("about 2 MiB"),
            ok(r#"{"memory": 2}"#),
            ok(r#"{"total": "2"}"#),
        ];
        for failure in failures {
            // The warm-up's predictor works; the first recorded run's fails.
            let program = Scripted::with(six_ok())
                .with_predictor("predict", vec![ok(r#"{"total": 2}"#), failure]);
            let mut messages = Vec::new();
            let mut store = InMemoryStore::default();
            let recorded = runner_with(&program, &FixedHttp(200))
                .run(&predicted_spec(PREDICTOR), &mut store, &mut |line| {
                    messages.push(line.to_string())
                })
                .unwrap();
            assert!(!recorded[0].completed, "{messages:?}");
            assert!(recorded[1].completed, "the next run has its own prediction");
            let names = names(&store, recorded[0].id);
            assert!(!names.contains(&"estimate".to_string()), "{names:?}");
            assert!(
                names.contains(&"service_peak_memory".to_string()),
                "what was measured is kept: {names:?}"
            );
            assert!(
                messages[1].contains("predictor of 'estimate'"),
                "{messages:?}"
            );
        }
    }

    #[test]
    fn an_interruption_while_a_predictor_runs_stops_the_spec() {
        let program = Scripted::default().with_predictor("predict", vec![Reply::Interrupted]);
        let mut store = InMemoryStore::default();
        let error = run_with_http(
            &predicted_spec(PREDICTOR),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap_err();
        assert!(matches!(error, RunnerError::Interrupted), "{error:?}");
        assert_eq!(program.events(), ["predict predict"]);
    }

    #[test]
    fn a_prediction_of_a_run_that_was_not_measured_is_not_recorded() {
        // The warm-up passes; the first recorded run's command fails, so it has no prompt_ms.
        let failed = Reply::Finished {
            stdout: "",
            code: Some(3),
            timed_out: false,
        };
        let replies = [ok(OUTPUT), failed]
            .into_iter()
            .chain((0..4).map(|_| ok(OUTPUT)))
            .collect();
        let program = Scripted::with(replies).with_predictor("predict", vec![]);
        let predictor = PREDICTOR
            .replace("service_peak_memory", "prompt_ms")
            .replace("MiB", "ms");
        let text = spec(&predictor);
        let mut store = InMemoryStore::default();
        let recorded = run_all(&text, &program, &mut store).unwrap();
        assert!(!recorded[0].completed);
        assert_eq!(
            names(&store, recorded[0].id),
            ["wall_time", "completed", "peak_memory"]
        );
    }

    /// A spec whose run is its service and a POST to it: no command.
    fn serviced_spec(lifetime: &str, extra: &str) -> Spec {
        Spec::parse(&format!(
            "spec = 1\nmeasurement = \"load\"\ntimeout = \"10m\"\nrepeat = 2\nwarmup = 1\n{extra}\n[http]\nurl = \"http://example.test/v1\"\nmethod = \"POST\"\nbody = \"hi {{model}}\"\n{SERVICE}lifetime = \"{lifetime}\"\n[grid]\nmodel = [\"a\", \"b\"]\n"
        ))
        .expect("a valid spec")
    }

    #[test]
    fn a_spec_without_a_command_runs_its_service_and_its_request() {
        let program = Scripted::default();
        let http = LoggingHttp(program.events.clone());
        let mut store = InMemoryStore::default();
        let recorded = runner_with(&program, &http)
            .run(&serviced_spec("run", ""), &mut store, &mut |_| {})
            .unwrap();
        assert_eq!(recorded.len(), 4);
        assert!(recorded.iter().all(|run| run.completed));
        assert_eq!(
            &program.events()[..4],
            [
                "start srv a",
                "ready",
                "request Post application/json hi a",
                "stop"
            ]
        );
        assert!(
            program.calls.lock().unwrap().is_empty(),
            "no command was started"
        );
        assert_eq!(
            names(&store, recorded[0].id),
            [
                "completed",
                "service_ready",
                "service_peak_memory",
                "service_peak_footprint",
                "http_first_byte",
                "http_total"
            ]
        );
        let run = store.get(recorded[0].id).unwrap();
        assert!(!run.data.conditions.contains_key("command"));
    }

    #[test]
    fn a_spec_without_a_command_does_not_pass_when_its_request_fails() {
        let program = Scripted::default();
        let mut store = InMemoryStore::default();
        struct ReadyButRefused;
        impl HttpClient for ReadyButRefused {
            fn send(&self, request: &Request, _: Duration) -> io::Result<HttpReply> {
                let status = if request.method == Method::Get {
                    200
                } else {
                    503
                };
                Ok(HttpReply {
                    status,
                    first_byte: Duration::from_millis(1),
                    total: Duration::from_millis(1),
                })
            }
        }
        let recorded = runner_with(&program, &ReadyButRefused)
            .run(&serviced_spec("cell", ""), &mut store, &mut |_| {})
            .unwrap();
        assert!(recorded.iter().all(|run| !run.completed));
    }

    #[test]
    fn the_peak_memory_of_a_service_is_recorded_on_every_run_with_either_lifetime() {
        for lifetime in ["run", "cell"] {
            let program = Scripted::with(six_ok());
            let mut store = InMemoryStore::default();
            let recorded = run_with_http(
                &spec_with_service(lifetime),
                &program,
                &FixedHttp(200),
                &mut store,
            )
            .unwrap();
            assert!(recorded.len() > 1, "{lifetime}");
            for run in &recorded {
                assert!(
                    names(&store, run.id).contains(&"service_peak_memory".to_string()),
                    "{lifetime}"
                );
            }
        }
    }

    #[test]
    fn a_cell_service_gives_its_peak_to_the_runs_of_its_cell_after_it_stops() {
        let program = Scripted::with(six_ok());
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(
            &spec_with_service("cell"),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap();
        let peaks: Vec<Value> = recorded
            .iter()
            .map(|run| observation(&store, run.id, "service_peak_memory").unwrap())
            .collect();
        assert!(peaks.windows(2).all(|pair| pair[0] == pair[1]), "{peaks:?}");
    }

    #[test]
    fn the_peak_memory_of_a_service_that_never_came_up_is_recorded_with_a_run_lifetime() {
        let program = Scripted::default();
        let text = format!("{SERVICE}lifetime = \"run\"\n").replace("5m", "1ms");
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(&spec(&text), &program, &NeverReady, &mut store).unwrap();
        assert!(recorded.iter().all(|run| !run.completed));
        assert_eq!(
            names(&store, recorded[0].id),
            ["completed", "service_peak_memory", "service_peak_footprint"]
        );
    }

    #[test]
    fn a_service_that_gives_no_peak_memory_records_none_and_its_run_still_passes() {
        let services = std::iter::repeat_with(|| Svc::NoPeakMemory)
            .take(16)
            .collect();
        let program = Scripted::with(six_ok()).with_services(services);
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(
            &spec_with_service("run"),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap();
        assert!(!recorded.is_empty());
        for run in &recorded {
            assert!(run.completed);
            let names = names(&store, run.id);
            assert!(
                !names.contains(&"service_peak_memory".to_string()),
                "{names:?}"
            );
            assert!(
                names.contains(&"service_peak_footprint".to_string()),
                "{names:?}"
            );
        }
    }

    #[test]
    fn a_service_whose_memory_cannot_be_read_stops_the_spec() {
        let program = Scripted::with(six_ok()).with_services(vec![Svc::Unreadable]);
        let mut store = InMemoryStore::default();
        let error = run_with_http(
            &spec_with_service("run"),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap_err();
        assert!(
            matches!(error, RunnerError::ServiceNotStarted(_)),
            "{error:?}"
        );
        assert_eq!(program.events().last().map(String::as_str), Some("stop"));
    }

    #[test]
    fn output_that_uses_a_prediction_name_is_a_failure() {
        let clash = r#"{"measurement":"x","observations":[{"name":"estimate","kind":"number","value":1,"unit":"MiB","better":"lower"}]}"#;
        let program = Scripted::with(vec![
            ok(OUTPUT),
            ok(clash),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(OUTPUT),
        ])
        .with_predictor("predict", vec![]);
        let mut store = InMemoryStore::default();
        let recorded = run_with_http(
            &predicted_spec(PREDICTOR),
            &program,
            &FixedHttp(200),
            &mut store,
        )
        .unwrap();
        assert!(!recorded[0].completed);
    }

    #[test]
    fn a_prediction_the_runs_cannot_pair_is_refused_before_anything_runs() {
        let cases = [
            // The name is the runner's.
            format!(
                "{SERVICE}lifetime = \"run\"\n{}",
                PREDICTOR.replace("name = \"estimate\"", "name = \"wall_time\"")
            ),
            // `completed` is a flag, not a number.
            (format!(
                "{SERVICE}lifetime = \"run\"\n{}",
                PREDICTOR.replace("of = \"service_peak_memory\"", "of = \"completed\"")
            )),
            // No request, so no request times.
            (format!(
                "{SERVICE}lifetime = \"run\"\n{}",
                PREDICTOR
                    .replace("of = \"service_peak_memory\"", "of = \"http_total\"")
                    .replace("MiB", "ms")
            )),
            // Milliseconds are not memory.
            (format!(
                "{SERVICE}lifetime = \"run\"\n{}",
                PREDICTOR.replace("unit = \"MiB\"", "unit = \"ms\"")
            )),
        ];
        for text in cases {
            let spec = spec(&text);
            assert!(
                matches!(check(&spec), Err(SpecError::Invalid(_))),
                "{text} should be refused"
            );
            let program = Scripted::default();
            let error = run_with_http(
                &spec,
                &program,
                &FixedHttp(200),
                &mut InMemoryStore::default(),
            )
            .unwrap_err();
            assert!(matches!(error, RunnerError::Spec(_)), "{error:?}");
            assert!(program.events().is_empty(), "{text}: something ran");
        }
        // Without a command, `of` must be the runner's.
        let printed = PREDICTOR.replace("service_peak_memory", "prompt_ms");
        assert!(matches!(
            check(&serviced_spec("run", &printed)),
            Err(SpecError::Invalid(_))
        ));
        assert!(check(&serviced_spec("run", PREDICTOR)).is_ok());
    }

    #[test]
    fn an_observation_the_command_prints_in_a_unit_the_prediction_cannot_take_stops_the_spec() {
        let predictor = PREDICTOR.replace("service_peak_memory", "prompt_ms");
        let spec = spec(&predictor);
        assert!(
            check(&spec).is_ok(),
            "the command's unit is known only when it prints"
        );
        let program = Scripted::with(six_ok()).with_predictor("predict", vec![]);
        let error = run_all(&spec, &program, &mut InMemoryStore::default()).unwrap_err();
        assert!(
            matches!(&error, RunnerError::Spec(SpecError::Invalid(detail)) if detail.contains("prompt_ms")),
            "{error:?}"
        );
    }

    #[test]
    fn every_listed_observation_is_recorded_by_a_full_spec() {
        let text = format!(
            "http = {{ url = \"http://example.test/ready\" }}\n{SERVICE}lifetime = \"run\"\n"
        );
        let full = spec(&text);
        let copied = copies_spec(2, "");
        for entry in RECORDED {
            let (without, with) = match entry.copies {
                CopiesRule::Both => (true, true),
                CopiesRule::Without => (true, false),
                CopiesRule::With => (false, true),
            };
            assert_eq!((entry.in_spec)(&full), without, "{}", entry.name);
            assert_eq!((entry.in_spec)(&copied), with, "{}", entry.name);
        }
        let here: Vec<&str> = RECORDED
            .iter()
            .filter(|r| r.copies != CopiesRule::With && !r.recorded_by(&full))
            .map(|r| r.name)
            .collect();
        let expected: &[&str] = if cfg!(target_os = "macos") {
            &[]
        } else {
            &["tree_peak_footprint", "service_peak_footprint"]
        };
        assert_eq!(here, expected, "only the footprint depends on the system");
        let plain = spec("");
        let in_plain: Vec<&str> = RECORDED
            .iter()
            .filter(|r| r.recorded_by(&plain))
            .map(|r| r.name)
            .collect();
        let expected_plain: &[&str] = if cfg!(target_os = "macos") {
            &[
                "wall_time",
                "peak_memory",
                "tree_peak_footprint",
                "completed",
            ]
        } else {
            &["wall_time", "peak_memory", "completed"]
        };
        assert_eq!(in_plain, expected_plain);
    }

    // ---- a service's footprint and a body read from a file (ADR 23x5) ----

    #[test]
    fn the_footprint_of_a_service_is_recorded_with_a_run_lifetime_when_the_port_gives_it() {
        for (lifetime, services, expected) in [
            ("run", vec![], true),
            ("cell", vec![], true),
            ("run", vec![Svc::NoFootprint; 6], false),
        ] {
            let program = Scripted::with(six_ok()).with_services(services);
            let mut store = InMemoryStore::default();
            let recorded = run_with_http(
                &spec_with_service(lifetime),
                &program,
                &FixedHttp(200),
                &mut store,
            )
            .unwrap();
            let footprint = observation(&store, recorded[0].id, "service_peak_footprint");
            if expected {
                assert_eq!(
                    footprint,
                    Some(Value::Number {
                        value: 5.0,
                        unit: "MiB".into(),
                        better: Direction::LowerIsBetter,
                    })
                );
                assert!(observation(&store, recorded[0].id, "service_peak_memory").is_some());
            } else {
                assert_eq!(footprint, None, "{lifetime}");
            }
        }
    }

    #[test]
    fn a_prediction_of_the_footprint_is_refused_where_it_is_not_recorded() {
        let predictor = PREDICTOR.replace("service_peak_memory", "service_peak_footprint");
        let result = check(&predicted_spec(&predictor));
        if cfg!(target_os = "macos") {
            assert!(result.is_ok(), "{result:?}");
            let program = Scripted::with(six_ok()).with_predictor("predict", vec![]);
            let mut store = InMemoryStore::default();
            let recorded = run_with_http(
                &predicted_spec(&predictor),
                &program,
                &FixedHttp(200),
                &mut store,
            )
            .unwrap();
            assert_eq!(
                observation(&store, recorded[0].id, "estimate"),
                Some(Value::Predicted {
                    predicted: 2.0,
                    measured: 5.0,
                    unit: "MiB".into(),
                })
            );
        } else {
            assert!(
                matches!(&result, Err(SpecError::Invalid(detail)) if detail.contains("service_peak_footprint")),
                "{result:?}"
            );
        }
        // A cell's service records the same footprint on each of its runs, so it can be predicted too.
        let cell = spec(&format!("{SERVICE}lifetime = \"cell\"\n{predictor}"));
        assert_eq!(check(&cell).is_ok(), cfg!(target_os = "macos"));
    }

    struct Scratch(tempfile::TempDir);

    impl std::ops::Deref for Scratch {
        type Target = std::path::Path;
        fn deref(&self) -> &Self::Target {
            self.0.path()
        }
    }

    fn scratch(name: &str) -> Scratch {
        Scratch(
            tempfile::Builder::new()
                .prefix(&format!("ledgerbook-runner-{name}-"))
                .tempdir()
                .unwrap(),
        )
    }

    /// A spec whose request is a POST of the file `body-{model}.json` in `dir`.
    fn body_file_spec(dir: &std::path::Path) -> Spec {
        spec(&format!(
            "[http]\nurl = \"http://example.test/v1\"\nmethod = \"POST\"\nbody_file = '{}'\n",
            dir.join("body-{model}.json").display()
        ))
    }

    #[test]
    fn a_body_file_is_read_with_its_placeholders_filled_in_and_its_path_recorded() {
        let dir = scratch("body-file");
        std::fs::write(dir.join("body-a.json"), "{\"prompt\": \"aaa\"}").unwrap();
        std::fs::write(dir.join("body-b.json"), [0xff, 0x00, 0x62]).unwrap();
        let program = Scripted::with(six_ok());
        let http = LoggingHttp(program.events.clone());
        let mut store = InMemoryStore::default();
        let recorded = runner_with(&program, &http)
            .run(&body_file_spec(&dir), &mut store, &mut |_| {})
            .unwrap();
        assert!(recorded.iter().all(|run| run.completed));
        let events = program.events();
        assert!(
            events.contains(&"request Post application/json {\"prompt\": \"aaa\"}".to_string()),
            "{events:?}"
        );
        assert!(
            events.contains(&format!(
                "request Post application/json {}",
                String::from_utf8_lossy(&[0xff, 0x00, 0x62])
            )),
            "the bytes are sent as they are: {events:?}"
        );
        let run = store.get(recorded[2].id).unwrap();
        let path = dir.join("body-b.json").display().to_string();
        assert_eq!(
            run.data.conditions.get("http_body_file"),
            Some(&path),
            "the path, with the grid values filled in, is a condition"
        );
        assert!(
            !format!("{:?}", run.data).contains("aaa"),
            "the contents are never recorded"
        );
    }

    #[test]
    fn a_missing_or_oversized_body_file_fails_the_run_and_says_why() {
        let dir = scratch("body-file-bad");
        // Cell a: no file. Cell b: one byte over the limit (a sparse file, so it costs no disk).
        std::fs::File::create(dir.join("body-b.json"))
            .unwrap()
            .set_len(MAX_BODY_FILE + 1)
            .unwrap();
        let program = Scripted::with(six_ok());
        let mut messages = Vec::new();
        let mut store = InMemoryStore::default();
        let recorded = runner_with(&program, &NoHttp)
            .run(&body_file_spec(&dir), &mut store, &mut |line| {
                messages.push(line.to_string())
            })
            .unwrap();
        assert!(recorded.iter().all(|run| !run.completed), "{messages:?}");
        assert!(
            messages[1].contains("body-a.json") && messages[1].contains("could not be read"),
            "{messages:?}"
        );
        assert!(
            messages[4].contains("body-b.json") && messages[4].contains("larger than the limit"),
            "{messages:?}"
        );
        let names = names(&store, recorded[0].id);
        // As with any request that fails, the command's own output is not kept.
        assert_eq!(names, ["wall_time", "completed", "peak_memory"]);
        assert!(store
            .get(recorded[0].id)
            .unwrap()
            .data
            .conditions
            .contains_key("http_body_file"));
    }

    #[test]
    fn a_body_file_of_exactly_the_limit_is_sent() {
        let dir = scratch("body-file-limit");
        for model in ["a", "b"] {
            std::fs::File::create(dir.join(format!("body-{model}.json")))
                .unwrap()
                .set_len(MAX_BODY_FILE)
                .unwrap();
        }
        let program = Scripted::with(six_ok());
        let mut store = InMemoryStore::default();
        let recorded = runner_with(&program, &FixedHttp(200))
            .run(&body_file_spec(&dir), &mut store, &mut |_| {})
            .unwrap();
        assert!(recorded.iter().all(|run| run.completed));
    }

    // ---- concurrent copies and observations read from JSON (ADR dz8c) ----

    /// A spec with one cell, no warm-up and one recorded run of `copies` copies.
    fn copies_spec(copies: u32, extra: &str) -> Spec {
        Spec::parse(&format!(
            "spec = 1\nmeasurement = \"many\"\ncommand = [\"bench\"]\ntimeout = \"10m\"\nrepeat = 1\ncopies = {copies}\n{extra}"
        ))
        .expect("a valid spec")
    }

    /// A run printing one number observation, `name`, in `unit`.
    fn printing(name: &str, value: f64, unit: &str) -> String {
        format!(
            r#"{{"measurement":"x","conditions":{{"engine":"e{value}"}},"observations":[{{"name":"{name}","kind":"number","value":{value},"unit":"{unit}","better":"lower"}},{{"name":"ok","kind":"flag","value":true}},{{"name":"note","kind":"text","value":"hi"}}]}}"#
        )
    }

    fn took(stdout: String, millis: u64) -> Reply {
        Reply::Took { stdout, millis }
    }

    fn lower(value: f64, unit: &str) -> Value {
        Value::Number {
            value,
            unit: unit.into(),
            better: Direction::LowerIsBetter,
        }
    }

    /// A program whose every execution waits until `n` executions run at once, for at most a few
    /// seconds, and records the most that ran at once.
    struct Together {
        n: usize,
        /// How many run now, and the most that ran at once.
        running: Mutex<(usize, usize)>,
        changed: std::sync::Condvar,
    }

    impl Program for Together {
        fn execute(&self, _: &Start, _: Option<Duration>) -> Result<Execution, sequester::Error> {
            let mut state = self.running.lock().unwrap();
            state.0 += 1;
            state.1 = state.1.max(state.0);
            self.changed.notify_all();
            let (mut state, _) = self
                .changed
                .wait_timeout_while(state, Duration::from_secs(5), |s| s.1 < self.n)
                .unwrap();
            state.0 -= 1;
            Scripted::reply(ok(OUTPUT))
        }

        fn start(&self, _: &Start) -> Result<Box<dyn Service>, sequester::Error> {
            panic!("no service was expected")
        }
    }

    #[test]
    fn copies_run_at_the_same_time_and_one_run_is_recorded_per_repetition() {
        let program = Together {
            n: 4,
            running: Mutex::new((0, 0)),
            changed: std::sync::Condvar::new(),
        };
        let spec = Spec::parse(
            "spec = 1\nmeasurement = \"many\"\ncommand = [\"bench\"]\ntimeout = \"10m\"\nrepeat = 2\nwarmup = 1\ncopies = 4\n",
        )
        .unwrap();
        let mut store = InMemoryStore::default();
        let recorded = run_all(&spec, &program, &mut store).unwrap();
        assert_eq!(
            program.running.lock().unwrap().1,
            4,
            "the four copies ran at once"
        );
        assert_eq!(recorded.len(), 2, "one run per repetition, none per copy");
        assert!(recorded.iter().all(|run| run.completed));
        assert_eq!(store.list(&Filter::default()).unwrap().len(), 2);
    }

    #[test]
    fn a_run_of_copies_records_their_times_how_many_passed_and_their_numbers_combined() {
        let program = Scripted::with(vec![
            took(printing("prompt_ms", 100.0, "ms"), 100),
            took(printing("prompt_ms", 600.0, "ms"), 900),
            took(printing("prompt_ms", 200.0, "ms"), 200),
        ]);
        let mut store = InMemoryStore::default();
        let recorded = run_all(&copies_spec(3, ""), &program, &mut store).unwrap();
        assert!(recorded[0].completed);
        assert!(program
            .calls
            .lock()
            .unwrap()
            .iter()
            .all(|(words, limit)| words == &["bench"] && *limit == Some(Duration::from_secs(600))));
        let run = store.get(recorded[0].id).unwrap();
        let names: Vec<&str> = run
            .data
            .observations
            .iter()
            .map(|o| o.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "prompt_ms_median",
                "prompt_ms_max",
                "prompt_ms_sum",
                "wall_time",
                "completed",
                "copy_time_median",
                "copy_time_max",
                "copies_passed"
            ],
            "no peak memory, and a copy's flag and text are not recorded"
        );
        let value = |name| observation(&store, recorded[0].id, name).unwrap();
        assert_eq!(value("prompt_ms_median"), lower(200.0, "ms"));
        assert_eq!(value("prompt_ms_max"), lower(600.0, "ms"));
        assert_eq!(value("prompt_ms_sum"), lower(900.0, "ms"));
        assert_eq!(value("copy_time_median"), lower(200.0, "ms"));
        assert_eq!(value("copy_time_max"), lower(900.0, "ms"));
        assert_eq!(
            value("copies_passed"),
            Value::Number {
                value: 3.0,
                unit: "copies".into(),
                better: Direction::HigherIsBetter,
            }
        );
        assert_eq!(value("completed"), Value::Flag(true));
        let conditions = &run.data.conditions;
        assert_eq!(conditions.get("copies").map(String::as_str), Some("3"));
        assert_eq!(conditions.get("command").map(String::as_str), Some("bench"));
        assert!(
            !conditions.contains_key("engine"),
            "the copies' own conditions are not recorded: {conditions:?}"
        );
    }

    #[test]
    fn a_copy_that_fails_fails_the_run_and_the_others_are_still_combined() {
        let program = Scripted::with(vec![
            took(printing("prompt_ms", 100.0, "ms"), 100),
            Reply::Finished {
                stdout: "",
                code: Some(3),
                timed_out: false,
            },
            took(printing("prompt_ms", 300.0, "ms"), 300),
        ]);
        let mut messages = Vec::new();
        let mut store = InMemoryStore::default();
        let recorded = runner(&program)
            .run(&copies_spec(3, ""), &mut store, &mut |line| {
                messages.push(line.to_string())
            })
            .unwrap();
        assert!(!recorded[0].completed);
        assert!(
            messages[0].contains("of 3: exit code 3"),
            "the reason names the copy: {messages:?}"
        );
        let value = |name| observation(&store, recorded[0].id, name);
        assert_eq!(value("completed"), Some(Value::Flag(false)));
        assert_eq!(value("prompt_ms_sum"), Some(lower(400.0, "ms")));
        assert_eq!(value("prompt_ms_median"), Some(lower(200.0, "ms")));
        assert_eq!(
            value("copies_passed"),
            Some(Value::Number {
                value: 2.0,
                unit: "copies".into(),
                better: Direction::HigherIsBetter,
            })
        );
        assert_eq!(
            value("copy_time_max"),
            Some(lower(300.0, "ms")),
            "every copy's time counts, the failed one's (250 ms) too"
        );
        assert_eq!(value("copy_time_median"), Some(lower(250.0, "ms")));
    }

    #[test]
    fn a_number_some_copies_left_out_or_gave_in_another_unit_is_not_combined() {
        let both = |load: f64, unit: &str| {
            format!(
                r#"{{"measurement":"x","observations":[{{"name":"prompt_ms","kind":"number","value":1,"unit":"ms","better":"lower"}},{{"name":"load","kind":"number","value":{load},"unit":"{unit}","better":"lower"}}]}}"#
            )
        };
        for (second, combined) in [
            (both(5000.0, "ms"), vec!["prompt_ms", "load"]),
            (both(5.0, "s"), vec!["prompt_ms"]),
            (printing("prompt_ms", 1.0, "ms"), vec!["prompt_ms"]),
        ] {
            let program = Scripted::with(vec![took(both(4000.0, "ms"), 10), took(second, 10)]);
            let mut store = InMemoryStore::default();
            let recorded = run_all(&copies_spec(2, ""), &program, &mut store).unwrap();
            assert!(recorded[0].completed);
            let expected: Vec<String> = combined
                .iter()
                .flat_map(|name| {
                    COMBINED
                        .iter()
                        .map(move |row| format!("{name}{}", row.suffix))
                })
                .collect();
            let names = names(&store, recorded[0].id);
            assert_eq!(&names[..expected.len()], expected, "{names:?}");
            assert_eq!(names[expected.len()], "wall_time", "{names:?}");
        }
    }

    #[test]
    fn a_copy_that_cannot_start_stops_the_spec_and_an_interruption_stops_it_too() {
        let program = Scripted::with(vec![ok(OUTPUT), Reply::NotStarted, ok(OUTPUT)]);
        let mut store = InMemoryStore::default();
        let error = run_all(&copies_spec(3, ""), &program, &mut store).unwrap_err();
        assert!(matches!(error, RunnerError::NotStarted(_)), "{error:?}");
        assert!(store.list(&Filter::default()).unwrap().is_empty());
        let program = Scripted::with(vec![Reply::NotStarted, Reply::Interrupted, ok(OUTPUT)]);
        let error = run_all(&copies_spec(3, ""), &program, &mut store).unwrap_err();
        assert!(matches!(error, RunnerError::Interrupted), "{error:?}");
    }

    #[test]
    fn a_grid_of_copies_starts_as_many_copies_as_each_cell_names() {
        let replies = (0..3).map(|_| ok(OUTPUT)).collect();
        let program = Scripted::with(replies);
        let spec = Spec::parse(
            "spec = 1\nmeasurement = \"many\"\ncommand = [\"bench\"]\ntimeout = \"10m\"\nrepeat = 1\n[grid]\ncopies = [1, 2]\n",
        )
        .unwrap();
        let mut store = InMemoryStore::default();
        let recorded = run_all(&spec, &program, &mut store).unwrap();
        assert_eq!(program.calls.lock().unwrap().len(), 3);
        let copies: Vec<(Option<String>, Option<Value>)> = recorded
            .iter()
            .map(|run| {
                let stored = store.get(run.id).unwrap();
                (
                    stored.data.conditions.get("copies").cloned(),
                    observation(&store, run.id, "copies_passed"),
                )
            })
            .collect();
        let passed = |n: f64| {
            Some(Value::Number {
                value: n,
                unit: "copies".into(),
                better: Direction::HigherIsBetter,
            })
        };
        assert_eq!(
            copies,
            [
                (Some("1".to_string()), passed(1.0)),
                (Some("2".to_string()), passed(2.0))
            ]
        );
        assert!(
            observation(&store, recorded[0].id, "peak_memory").is_none(),
            "one copy is still copies: no peak memory"
        );
    }

    #[test]
    fn a_copys_output_may_not_use_a_name_the_runner_records_or_combines_into() {
        for name in ["wall_time", "copy_time", "copies_passed", &"n".repeat(125)] {
            let program = Scripted::with(vec![ok(OUTPUT), took(printing(name, 1.0, "ms"), 1)]);
            let mut messages = Vec::new();
            let recorded = runner(&program)
                .run(
                    &copies_spec(2, ""),
                    &mut InMemoryStore::default(),
                    &mut |line| messages.push(line.to_string()),
                )
                .unwrap();
            assert!(!recorded[0].completed, "{name}");
            assert!(
                messages[0].contains("its output uses the name"),
                "{messages:?}"
            );
        }
        let program = Scripted::with(vec![ok(OUTPUT), took(printing("copy_time", 1.0, "ms"), 1)]);
        let recorded = run_all(
            &spec_without_grid(""),
            &program,
            &mut InMemoryStore::default(),
        );
        assert!(
            recorded.unwrap()[0].completed,
            "without copies, copy_time combines into nothing"
        );
    }

    /// A spec with one cell, no warm-up and one recorded run, without copies.
    fn spec_without_grid(extra: &str) -> Spec {
        Spec::parse(&format!(
            "spec = 1\nmeasurement = \"one\"\ncommand = [\"bench\"]\ntimeout = \"10m\"\nrepeat = 2\n{extra}"
        ))
        .expect("a valid spec")
    }

    const OBSERVE: &str = "[[observe]]\nname = \"peak\"\npointer = \"/memory/peak\"\nunit = \"MiB\"\nbetter = \"lower\"\n[[observe]]\nname = \"ok\"\npointer = \"/ok\"\nkind = \"flag\"\n[[observe]]\nname = \"engine\"\npointer = \"/engine\"\nkind = \"text\"\n";

    fn json_output(peak: f64) -> String {
        format!(
            r#"{{"memory": {{"peak": {peak}}}, "ok": true, "engine": "llama", "measurement": "ignored"}}"#
        )
    }

    #[test]
    fn observe_entries_read_the_commands_json_as_observations() {
        let program = Scripted::with(vec![took(json_output(812.5), 1), took(json_output(1.0), 1)]);
        let mut store = InMemoryStore::default();
        let recorded = run_all(&spec_without_grid(OBSERVE), &program, &mut store).unwrap();
        assert!(recorded.iter().all(|run| run.completed));
        assert_eq!(
            names(&store, recorded[0].id),
            [
                "peak",
                "ok",
                "engine",
                "wall_time",
                "completed",
                "peak_memory"
            ]
        );
        assert_eq!(
            observation(&store, recorded[0].id, "peak"),
            Some(lower(812.5, "MiB"))
        );
        assert_eq!(
            observation(&store, recorded[0].id, "ok"),
            Some(Value::Flag(true))
        );
        assert_eq!(
            observation(&store, recorded[0].id, "engine"),
            Some(Value::Text("llama".into()))
        );
    }

    #[test]
    fn a_run_whose_equals_value_differs_is_not_completed_and_says_what_it_must_be() {
        let spec = spec_without_grid(
            "[[observe]]\nname = \"status\"\npointer = \"/status\"\nunit = \"code\"\nequals = 0\n",
        );
        let program = Scripted::with(vec![
            took(r#"{"status": 0}"#.to_string(), 1),
            took(r#"{"status": 1}"#.to_string(), 1),
        ]);
        let mut messages = Vec::new();
        let mut store = InMemoryStore::default();
        let recorded = runner(&program)
            .run(&spec, &mut store, &mut |line| {
                messages.push(line.to_string())
            })
            .unwrap();
        let passed: Vec<bool> = recorded.iter().map(|run| run.completed).collect();
        assert_eq!(passed, [true, false]);
        assert!(
            messages[1].contains("'/status' is 1 where observe 'status' must be 0"),
            "{messages:?}"
        );
        assert_eq!(
            observation(&store, recorded[0].id, "status"),
            Some(Value::Number {
                value: 0.0,
                unit: "code".into(),
                better: Direction::NoPreference,
            }),
            "a passing run keeps its value"
        );
    }

    #[test]
    fn a_pointer_that_finds_nothing_or_output_that_is_not_json_fails_the_run_and_names_why() {
        let renamed = r#"{"memory": {"peak_mib": 812}, "ok": true, "engine": "llama"}"#.to_string();
        let program = Scripted::with(vec![took(renamed, 1), ok("took 8 ms")]);
        let mut messages = Vec::new();
        let mut store = InMemoryStore::default();
        let recorded = runner(&program)
            .run(&spec_without_grid(OBSERVE), &mut store, &mut |line| {
                messages.push(line.to_string())
            })
            .unwrap();
        assert!(recorded.iter().all(|run| !run.completed));
        assert!(
            messages[0].contains("'/memory/peak' found nothing"),
            "{messages:?}"
        );
        assert!(messages[1].contains("not JSON"), "{messages:?}");
        assert_eq!(
            names(&store, recorded[0].id),
            ["wall_time", "completed", "peak_memory"],
            "what the pointers did find is not kept"
        );
    }

    // ---- a command whose output is not read (ADR dz8c) ----

    #[test]
    fn with_output_none_a_command_that_prints_nothing_or_text_passes_with_what_the_runner_records()
    {
        let program = Scripted::with(vec![ok(""), ok("took 8 ms, not JSON")]);
        let mut store = InMemoryStore::default();
        let recorded = run_all(
            &spec_without_grid("output = \"none\""),
            &program,
            &mut store,
        )
        .unwrap();
        assert_eq!(recorded.len(), 2);
        assert!(recorded.iter().all(|run| run.completed));
        for run in &recorded {
            assert_eq!(
                names(&store, run.id),
                ["wall_time", "completed", "peak_memory"]
            );
        }
        assert!(program
            .stdouts
            .lock()
            .unwrap()
            .iter()
            .all(|to| *to == sequester::Stdout::Discard));
    }

    #[test]
    fn with_output_none_a_command_that_exits_1_does_not_pass_and_names_its_exit_code() {
        let failing = Reply::Finished {
            stdout: "",
            code: Some(1),
            timed_out: false,
        };
        let program = Scripted::with(vec![failing, ok("")]);
        let mut messages = Vec::new();
        let mut store = InMemoryStore::default();
        let recorded = runner(&program)
            .run(
                &spec_without_grid("output = \"none\""),
                &mut store,
                &mut |line| messages.push(line.to_string()),
            )
            .unwrap();
        assert!(!recorded[0].completed);
        assert!(recorded[1].completed);
        assert!(messages[0].contains("exit code 1"), "{messages:?}");
    }

    #[test]
    fn a_spec_that_reads_its_output_keeps_it() {
        let program = Scripted::with(vec![ok(OUTPUT), ok(OUTPUT)]);
        run_all(
            &spec_without_grid(""),
            &program,
            &mut InMemoryStore::default(),
        )
        .unwrap();
        assert!(program
            .stdouts
            .lock()
            .unwrap()
            .iter()
            .all(|to| *to == sequester::Stdout::Keep));
    }

    #[test]
    fn copies_read_their_json_with_observe_and_combine_its_numbers() {
        let program = Scripted::with(vec![
            took(json_output(100.0), 1),
            took(json_output(300.0), 1),
            took(
                r#"{"memory": {}, "ok": true, "engine": "x"}"#.to_string(),
                1,
            ),
        ]);
        let mut store = InMemoryStore::default();
        let recorded = run_all(&copies_spec(3, OBSERVE), &program, &mut store).unwrap();
        assert!(
            !recorded[0].completed,
            "a copy whose pointer found nothing failed"
        );
        assert_eq!(
            names(&store, recorded[0].id),
            [
                "peak_median",
                "peak_max",
                "peak_sum",
                "wall_time",
                "completed",
                "copy_time_median",
                "copy_time_max",
                "copies_passed"
            ]
        );
        assert_eq!(
            observation(&store, recorded[0].id, "peak_sum"),
            Some(lower(400.0, "MiB"))
        );
    }

    #[test]
    fn a_run_of_copies_records_what_the_table_of_combinations_says() {
        let program = Scripted::with(vec![took(json_output(2.0), 1), took(json_output(4.0), 1)]);
        let mut store = InMemoryStore::default();
        let recorded = run_all(&copies_spec(2, OBSERVE), &program, &mut store).unwrap();
        let listed: Vec<String> = COMBINED
            .iter()
            .map(|row| format!("peak{}", row.suffix))
            .collect();
        let combined: Vec<String> = names(&store, recorded[0].id)
            .into_iter()
            .filter(|name| name.starts_with("peak"))
            .collect();
        assert_eq!(combined, listed, "the table and the runner disagree");
        let mut suffixes: Vec<&str> = COMBINED.iter().map(|row| row.suffix).collect();
        suffixes.sort_unstable();
        suffixes.dedup();
        assert_eq!(suffixes.len(), COMBINED.len());
        assert!(COMBINED.iter().all(|row| !row.when.is_empty()));
    }

    #[test]
    fn an_observe_name_the_runner_records_or_combines_into_is_refused_before_anything_runs() {
        let entry = |name: &str, kind: &str| {
            format!("[[observe]]\nname = \"{name}\"\npointer = \"/x\"\n{kind}\n")
        };
        let number = "unit = \"ms\"";
        let refused = [
            spec_without_grid(&entry("wall_time", number)),
            spec_without_grid(&entry("copies_passed", "kind = \"flag\"")),
            copies_spec(2, &entry("copy_time", number)),
            copies_spec(2, &entry(&"n".repeat(122), number)),
        ];
        for spec in &refused {
            assert!(
                matches!(check(spec), Err(SpecError::Invalid(_))),
                "{:?} should be refused",
                spec.observe
            );
            let program = Scripted::default();
            let error = run_all(spec, &program, &mut InMemoryStore::default()).unwrap_err();
            assert!(matches!(error, RunnerError::Spec(_)), "{error:?}");
            assert!(program.calls.lock().unwrap().is_empty());
        }
        for spec in [
            spec_without_grid(&entry("copy_time", number)),
            spec_without_grid(&entry(&"n".repeat(122), number)),
            copies_spec(2, &entry("copy_time", "kind = \"flag\"")),
            copies_spec(2, &entry(&"n".repeat(121), number)),
        ] {
            assert!(check(&spec).is_ok(), "{:?}", spec.observe);
        }
    }

    #[test]
    fn a_prediction_of_an_observe_entry_is_checked_against_its_kind_and_unit() {
        let predictor = |of: &str, unit: &str| {
            PREDICTOR
                .replace("service_peak_memory", of)
                .replace("MiB", unit)
                .replace(" \"{model}\"", "")
        };
        let ok_spec = spec_without_grid(&format!("{OBSERVE}{}", predictor("peak", "GiB")));
        assert!(check(&ok_spec).is_ok());
        let program = Scripted::with(vec![took(json_output(512.0), 1), took(json_output(1.0), 1)])
            .with_predictor("predict", (0..2).map(|_| ok(r#"{"total": 1}"#)).collect());
        let mut store = InMemoryStore::default();
        let recorded = run_all(&ok_spec, &program, &mut store).unwrap();
        assert_eq!(
            observation(&store, recorded[0].id, "estimate"),
            Some(Value::Predicted {
                predicted: 1024.0,
                measured: 512.0,
                unit: "MiB".into(),
            })
        );
        for (of, unit) in [("ok", "MiB"), ("peak", "ms"), ("missing", "MiB")] {
            let spec = spec_without_grid(&format!("{OBSERVE}{}", predictor(of, unit)));
            assert!(
                matches!(check(&spec), Err(SpecError::Invalid(_))),
                "{of} in {unit} should be refused"
            );
        }
    }

    // ---- the workflow of ADR yufv ----

    fn workflow(extra: &str) -> Spec {
        Spec::parse(&format!(
            "spec = 1\nmeasurement = \"build\"\ncommand = [\"bench\", \"{{model}}\"]\ntimeout = \"10m\"\nrepeat = 2\n{extra}\n[grid]\nmodel = [\"a\", \"b\"]\n"
        ))
        .expect("a valid spec")
    }

    fn took_ms(millis: u64) -> Reply {
        Reply::Took {
            stdout: OUTPUT.to_string(),
            millis,
        }
    }

    fn programs(program: &Scripted) -> Vec<String> {
        program
            .calls
            .lock()
            .unwrap()
            .iter()
            .map(|(words, _)| words.join(" "))
            .collect()
    }

    fn wall_times(store: &InMemoryStore) -> Vec<f64> {
        store
            .list(&Filter::default())
            .unwrap()
            .iter()
            .map(|run| {
                run.data
                    .observations
                    .iter()
                    .find_map(|o| match (&o.name[..], &o.value) {
                        ("wall_time", Value::Number { value, .. }) => Some(*value),
                        _ => None,
                    })
                    .unwrap()
            })
            .collect()
    }

    #[test]
    fn prepare_and_cleanup_run_around_every_run_and_are_not_timed() {
        // prepare (9 s), command (250 ms), cleanup (7 s), four times.
        let program = Scripted::with(
            (0..4)
                .flat_map(|_| [took_ms(9_000), took_ms(250), took_ms(7_000)])
                .collect(),
        );
        let mut store = InMemoryStore::default();
        let spec = workflow("prepare = [\"fresh\", \"{model}\"]\ncleanup = [\"tidy\"]");
        run_all(&spec, &program, &mut store).unwrap();
        assert_eq!(
            programs(&program)[..3],
            ["fresh a", "bench a", "tidy"],
            "prepare, the command, cleanup"
        );
        assert_eq!(wall_times(&store), [250.0; 4], "only the command is timed");
    }

    #[test]
    fn a_prepare_that_fails_skips_the_command_and_a_cleanup_that_fails_fails_the_run() {
        let failed = Reply::Finished {
            stdout: "",
            code: Some(3),
            timed_out: false,
        };
        let program = Scripted::with(vec![
            failed.clone(),
            ok(""),
            ok(OUTPUT),
            ok(OUTPUT),
            failed,
            ok(OUTPUT),
            ok(OUTPUT),
            ok(""),
            ok(OUTPUT),
            ok(OUTPUT),
            ok(""),
        ]);
        let mut store = InMemoryStore::default();
        let spec = workflow("prepare = [\"fresh\"]\ncleanup = [\"tidy\"]");
        let recorded = run_all(&spec, &program, &mut store).unwrap();
        assert_eq!(
            recorded.iter().map(|r| r.completed).collect::<Vec<_>>(),
            [false, false, true, true]
        );
        assert_eq!(
            programs(&program)[..2],
            ["fresh", "tidy"],
            "the command did not run after a failed prepare; the cleanup did"
        );
    }

    #[test]
    fn setup_runs_once_and_one_that_fails_records_nothing() {
        let program = Scripted::with((0..5).map(|_| ok(OUTPUT)).collect());
        let mut store = InMemoryStore::default();
        run_all(&workflow("setup = [\"warm\"]"), &program, &mut store).unwrap();
        let calls = programs(&program);
        assert_eq!(calls[0], "warm");
        assert_eq!(calls.iter().filter(|c| *c == "warm").count(), 1);

        let failing = Scripted::with(vec![Reply::Finished {
            stdout: "",
            code: Some(1),
            timed_out: false,
        }]);
        let mut empty = InMemoryStore::default();
        let error = run_all(&workflow("setup = [\"warm\"]"), &failing, &mut empty).unwrap_err();
        assert!(matches!(error, RunnerError::SetupFailed(_)), "{error}");
        assert!(empty.list(&Filter::default()).unwrap().is_empty());
    }

    #[test]
    fn interleaved_runs_go_round_by_round_and_record_their_order_and_batch() {
        let program = Scripted::with((0..4).map(|_| ok(OUTPUT)).collect());
        let mut store = InMemoryStore::default();
        run_all(&workflow("order = \"interleaved\""), &program, &mut store).unwrap();
        assert_eq!(
            programs(&program),
            ["bench a", "bench b", "bench a", "bench b"]
        );
        let run = store.get(RunId(1)).unwrap();
        assert_eq!(
            run.data.conditions.get("order").map(String::as_str),
            Some("interleaved")
        );
        assert_eq!(
            run.data.conditions.get("batch").map(String::as_str),
            Some("b1")
        );
        assert_eq!(run.data.conditions.get("order_seed"), None);
    }

    #[test]
    fn shuffled_runs_use_the_spec_seed_or_the_runners_and_record_it() {
        let program = Scripted::with((0..4).map(|_| ok(OUTPUT)).collect());
        let mut store = InMemoryStore::default();
        run_all(
            &workflow("order = \"shuffled\"\nseed = 42"),
            &program,
            &mut store,
        )
        .unwrap();
        let run = store.get(RunId(1)).unwrap();
        assert_eq!(
            run.data.conditions.get("order_seed").map(String::as_str),
            Some("42")
        );
        let expected: Vec<String> = run_order(2, 2, Order::Shuffled { seed: 42 })
            .iter()
            .map(|(cell, _)| format!("bench {}", ["a", "b"][*cell]))
            .collect();
        assert_eq!(programs(&program), expected);

        let unseeded = Scripted::with((0..4).map(|_| ok(OUTPUT)).collect());
        let mut store = InMemoryStore::default();
        run_all(&workflow("order = \"shuffled\""), &unseeded, &mut store).unwrap();
        let run = store.get(RunId(1)).unwrap();
        assert_eq!(
            run.data.conditions.get("order_seed").map(String::as_str),
            Some("1"),
            "the runner's seed"
        );
    }

    #[test]
    fn the_variables_reach_the_command_and_its_steps_and_a_cell_has_its_own_command() {
        let program = Scripted::with((0..6).map(|_| ok(OUTPUT)).collect());
        let mut store = InMemoryStore::default();
        let spec = Spec::parse(
            "spec = 1\nmeasurement = \"m\"\ncommand = [\"bench\"]\ntimeout = \"1m\"\nrepeat = 1\nprepare = [\"fresh\"]\nenv = { MODE = \"{cell}\" }\n[[cell]]\nname = \"docker\"\ncommand = [\"docker-run\"]\nenv = { EXTRA = \"1\" }\nconditions = { place = \"vm\" }\n[[cell]]\nname = \"host\"\n",
        )
        .unwrap();
        run_all(&spec, &program, &mut store).unwrap();
        assert_eq!(
            programs(&program),
            ["fresh", "docker-run", "fresh", "bench"]
        );
        let envs = program.envs.lock().unwrap().clone();
        assert_eq!(
            envs[1],
            [
                ("EXTRA".to_string(), "1".to_string()),
                ("MODE".to_string(), "docker".to_string())
            ]
        );
        assert_eq!(envs[0], envs[1], "prepare has the same variables");
        assert_eq!(envs[3], [("MODE".to_string(), "host".to_string())]);
        let runs = store.list(&Filter::default()).unwrap();
        assert_eq!(runs[0].data.group.as_deref(), Some("docker"));
        assert_eq!(
            runs[0].data.conditions.get("place").map(String::as_str),
            Some("vm")
        );
        assert_eq!(runs[1].data.group.as_deref(), Some("host"));
    }

    #[test]
    fn conditions_are_read_at_the_start_from_commands_and_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("runner.bin"), b"abc").unwrap();
        let program = Scripted::with(
            std::iter::once(ok("6.12\n"))
                .chain((0..4).map(|_| ok(OUTPUT)))
                .collect(),
        );
        let mut store = InMemoryStore::default();
        let spec = workflow("conditions_from = { kernel = [\"uname\", \"-r\"] }\ndigests = { runner = \"runner.bin\" }");
        let mut runner = runner(&program);
        runner.spec_dir = None;
        let cwd_file = dir.path().join("runner.bin");
        let spec_text = format!(
            "spec = 1\nmeasurement = \"build\"\ncommand = [\"bench\", \"{{model}}\"]\ntimeout = \"10m\"\nrepeat = 2\nconditions_from = {{ kernel = [\"uname\", \"-r\"] }}\ndigests = {{ runner = '{}' }}\n[grid]\nmodel = [\"a\", \"b\"]\n",
            cwd_file.display()
        );
        let _ = spec;
        let spec = Spec::parse(&spec_text).unwrap();
        runner.run(&spec, &mut store, &mut |_| {}).unwrap();
        let run = store.get(RunId(1)).unwrap();
        assert_eq!(
            run.data.conditions.get("kernel").map(String::as_str),
            Some("6.12")
        );
        assert_eq!(
            run.data.conditions.get("runner_sha256").map(String::as_str),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );

        let missing = Spec::parse(&spec_text.replace("runner.bin", "not-there.bin")).unwrap();
        let none = Scripted::with(vec![ok("6.12\n")]);
        let error = runner_with(&none, &NoHttp)
            .run(&missing, &mut InMemoryStore::default(), &mut |_| {})
            .unwrap_err();
        assert!(matches!(error, RunnerError::SetupFailed(_)), "{error}");
    }

    // ---- many runs from one command (ADR dz8c) ----

    /// How a printing command ends.
    #[derive(Clone, Copy)]
    enum End {
        Exit(i32),
        TimedOut,
        Interrupted,
    }

    /// A command that hands its output in the pieces it is given, logging each, then ends as it is
    /// told; one script per execution. Its steps (prepare, cleanup) succeed, unless the program is
    /// named `fail`.
    #[derive(Default)]
    struct Printer {
        scripts: Mutex<VecDeque<(Vec<Vec<u8>>, End)>>,
        events: Arc<Mutex<Vec<String>>>,
    }

    impl Printer {
        fn with(scripts: Vec<(Vec<&str>, End)>) -> Printer {
            Printer {
                scripts: Mutex::new(
                    scripts
                        .into_iter()
                        .map(|(pieces, end)| {
                            (
                                pieces.into_iter().map(|p| p.as_bytes().to_vec()).collect(),
                                end,
                            )
                        })
                        .collect(),
                ),
                ..Printer::default()
            }
        }

        fn log(&self, event: String) {
            self.events.lock().unwrap().push(event);
        }

        fn events(&self) -> Vec<String> {
            self.events.lock().unwrap().clone()
        }
    }

    fn ended(code: Option<i32>, timed_out: bool) -> Execution {
        Execution {
            stdout: Vec::new(),
            stderr_tail: Vec::new(),
            code,
            elapsed: Duration::from_millis(250),
            peak_memory: Some(2 * 1_048_576),
            tree_peak_footprint: None,
            timed_out,
        }
    }

    impl Program for Printer {
        fn execute(
            &self,
            start: &Start,
            _: Option<Duration>,
        ) -> Result<Execution, sequester::Error> {
            let program = start.program().to_string_lossy().into_owned();
            self.log(format!("step {program}"));
            Ok(ended(Some(if program == "fail" { 1 } else { 0 }), false))
        }

        fn execute_streaming(
            &self,
            _: &Start,
            _: Option<Duration>,
            stdout: &mut dyn FnMut(&[u8]),
        ) -> Result<Execution, sequester::Error> {
            self.log("command".to_string());
            let (pieces, end) = self
                .scripts
                .lock()
                .unwrap()
                .pop_front()
                .expect("the command was started more often than scripted");
            for piece in pieces {
                self.log("piece".to_string());
                stdout(&piece);
            }
            match end {
                End::Exit(code) => Ok(ended(Some(code), false)),
                End::TimedOut => Ok(ended(None, true)),
                End::Interrupted => Err(sequester::Error::Interrupted),
            }
        }

        fn start(&self, _: &Start) -> Result<Box<dyn Service>, sequester::Error> {
            panic!("a spec with lines starts no service")
        }
    }

    /// A spec with lines, one recorded execution unless `extra` sets `repeat`.
    fn lines_spec(extra: &str) -> Spec {
        let repeat = if extra.contains("repeat =") {
            ""
        } else {
            "repeat = 1\n"
        };
        Spec::parse(&format!(
            "spec = 1\nmeasurement = \"cases\"\ncommand = [\"run-cases\"]\ntimeout = \"10m\"\n{repeat}output = \"lines\"\ngroup = \"g\"\n{extra}\n"
        ))
        .expect("a valid spec")
    }

    fn case(ok: bool) -> String {
        format!(
            "{{\"measurement\":\"x\",\"conditions\":{{\"case\":\"c\"}},\"observations\":[{{\"name\":\"ok\",\"kind\":\"flag\",\"value\":{ok}}}]}}\n"
        )
    }

    /// Runs a spec with the printer, logging each progress line that records a run into its events.
    fn run_printing(
        spec: &Spec,
        printer: &Printer,
        store: &mut InMemoryStore,
    ) -> Result<Vec<RecordedRun>, RunnerError> {
        let events = printer.events.clone();
        runner(printer).run(spec, store, &mut |line| {
            if line.contains("recorded as") {
                events.lock().unwrap().push(format!("recorded: {line}"));
            }
        })
    }

    fn names_of(store: &InMemoryStore, id: RunId) -> Vec<String> {
        names(store, id)
    }

    #[test]
    fn each_line_is_recorded_as_a_run_as_soon_as_it_is_read() {
        let (one, two) = (case(true), case(false));
        let whole = format!("{one}{two}");
        let (first, rest) = whole.split_at(one.len() + 10);
        let printer = Printer::with(vec![(vec![first, rest], End::Exit(0))]);
        let mut store = InMemoryStore::default();
        let recorded = run_printing(&lines_spec(""), &printer, &mut store).unwrap();
        assert_eq!(recorded.len(), 2);
        assert!(recorded.iter().all(|run| run.completed && run.cell == 1));
        let events = printer.events();
        assert_eq!(events[0], "command");
        assert_eq!(events[1], "piece");
        assert!(
            events[2].starts_with("recorded: ") && events[2].contains("line 1: completed"),
            "{events:?}"
        );
        assert_eq!(
            events[3], "piece",
            "the first line is recorded before the next piece comes"
        );
        assert!(events[4].contains("line 2: completed"), "{events:?}");
        let run = store.get(recorded[0].id).unwrap();
        assert_eq!(names_of(&store, recorded[0].id), ["ok", "completed"]);
        assert_eq!(run.data.group.as_deref(), Some("g"));
        assert_eq!(run.data.measurement, "cases");
        for key in ["case", "batch", "command", "spec_sha256", "os"] {
            assert!(run.data.conditions.contains_key(key), "{key}");
        }
        assert_eq!(
            store.get(recorded[1].id).unwrap().data.observations[0].value,
            Value::Flag(false),
            "a flag the line prints is its own; the line still passed"
        );
    }

    #[test]
    fn a_line_that_is_not_a_run_does_not_pass_and_names_its_number_and_the_next_are_read() {
        let output = format!("{}\nnot json\n{}", case(true), case(true));
        let printer = Printer::with(vec![(vec![&output], End::Exit(0))]);
        let mut store = InMemoryStore::default();
        let recorded = run_printing(&lines_spec(""), &printer, &mut store).unwrap();
        let passed: Vec<bool> = recorded.iter().map(|run| run.completed).collect();
        assert_eq!(passed, [true, false, true]);
        assert_eq!(names_of(&store, recorded[1].id), ["completed"]);
        let events = printer.events();
        assert!(
            events
                .iter()
                .any(|e| e.contains("line 3: not completed (line 3: its output is not a run")),
            "{events:?}"
        );
        assert!(
            events.iter().any(|e| e.contains("line 4: completed")),
            "{events:?}"
        );
    }

    #[test]
    fn a_failed_execution_keeps_its_runs_and_adds_one_that_did_not_pass() {
        let one = case(true);
        let cut = &one[..20];
        let printer = Printer::with(vec![
            (vec![&one, &one], End::Exit(3)),
            (vec![&one, cut], End::TimedOut),
        ]);
        let mut store = InMemoryStore::default();
        let recorded = run_printing(&lines_spec("repeat = 2\n"), &printer, &mut store).unwrap();
        let passed: Vec<bool> = recorded.iter().map(|run| run.completed).collect();
        assert_eq!(
            passed,
            [true, true, false, true, false],
            "a line cut by the limit is not read"
        );
        assert_eq!(names_of(&store, recorded[2].id), ["completed"]);
        let events = printer.events();
        assert!(
            events
                .iter()
                .any(|e| e.contains("not completed (the command exited with code 3)")),
            "{events:?}"
        );
        assert!(
            events.iter().any(|e| e.contains(
                "not completed (the command was stopped after its time limit of 10 min)"
            )),
            "{events:?}"
        );
    }

    #[test]
    fn an_interruption_keeps_the_runs_already_recorded() {
        let one = case(true);
        let printer = Printer::with(vec![(vec![&one, &one], End::Interrupted)]);
        let mut store = InMemoryStore::default();
        let error = run_printing(&lines_spec(""), &printer, &mut store).unwrap_err();
        assert!(matches!(error, RunnerError::Interrupted), "{error:?}");
        assert_eq!(store.list(&Filter::default()).unwrap().len(), 2);
    }

    #[test]
    fn warm_up_lines_are_not_recorded_and_the_steps_run_once_per_execution() {
        let one = case(true);
        let printer = Printer::with(vec![
            (vec![&one, &one], End::Exit(0)),
            (vec![&one, &one, &one], End::Exit(0)),
        ]);
        let mut store = InMemoryStore::default();
        let spec = lines_spec("warmup = 1\nprepare = [\"prep\"]\ncleanup = [\"clean\"]\n");
        let recorded = run_printing(&spec, &printer, &mut store).unwrap();
        assert_eq!(recorded.len(), 3);
        let steps: Vec<String> = printer
            .events()
            .into_iter()
            .filter(|e| e.starts_with("step") || e == "command")
            .collect();
        assert_eq!(
            steps,
            [
                "step prep",
                "command",
                "step clean",
                "step prep",
                "command",
                "step clean"
            ]
        );
    }

    #[test]
    fn a_failed_step_or_an_output_with_no_line_is_one_run_that_did_not_pass() {
        let printer = Printer::with(vec![(vec!["\n  \n"], End::Exit(0))]);
        let mut store = InMemoryStore::default();
        let recorded = run_printing(&lines_spec(""), &printer, &mut store).unwrap();
        assert_eq!(recorded.len(), 1);
        assert!(!recorded[0].completed);
        assert!(printer
            .events()
            .iter()
            .any(|e| e.contains("printed no line")));

        let printer = Printer::with(vec![]);
        let mut store = InMemoryStore::default();
        let recorded =
            run_printing(&lines_spec("prepare = [\"fail\"]\n"), &printer, &mut store).unwrap();
        assert_eq!(recorded.len(), 1, "the command did not run");
        assert!(!recorded[0].completed);

        let one = case(true);
        let printer = Printer::with(vec![(vec![&one], End::Exit(0))]);
        let mut store = InMemoryStore::default();
        let recorded =
            run_printing(&lines_spec("cleanup = [\"fail\"]\n"), &printer, &mut store).unwrap();
        let passed: Vec<bool> = recorded.iter().map(|run| run.completed).collect();
        assert_eq!(passed, [true, false]);
    }

    #[test]
    fn a_line_is_stamped_when_it_is_read_unless_it_gives_its_own_time() {
        let own = r#"{"measurement":"x","recorded_at_ms":42,"observations":[{"name":"ok","kind":"flag","value":true}]}"#;
        let output = format!("{own}\n{}", case(true));
        let printer = Printer::with(vec![(vec![&output], End::Exit(0))]);
        let mut store = InMemoryStore::default();
        let recorded = run_printing(&lines_spec(""), &printer, &mut store).unwrap();
        assert_eq!(store.get(recorded[0].id).unwrap().data.recorded_at_ms, 42);
        assert_eq!(
            store.get(recorded[1].id).unwrap().data.recorded_at_ms,
            1_000
        );
    }

    #[test]
    fn observe_entries_read_each_line() {
        let output = "{\"ok\": true}\n{\"ok\": 3}\n";
        let printer = Printer::with(vec![(vec![output], End::Exit(0))]);
        let mut store = InMemoryStore::default();
        let spec = lines_spec("[[observe]]\nname = \"ok\"\npointer = \"/ok\"\nkind = \"flag\"\n");
        let recorded = run_printing(&spec, &printer, &mut store).unwrap();
        let passed: Vec<bool> = recorded.iter().map(|run| run.completed).collect();
        assert_eq!(
            passed,
            [true, false],
            "a pointer that finds no flag fails its line"
        );
        assert_eq!(names_of(&store, recorded[0].id), ["ok", "completed"]);
    }

    #[test]
    fn past_a_limit_the_output_stops_being_read_and_one_run_names_the_limit() {
        let one = case(true);
        let many = one.repeat(MAX_LINES + 5);
        let printer = Printer::with(vec![(vec![&many], End::Exit(0))]);
        let mut store = InMemoryStore::default();
        let recorded = run_printing(&lines_spec(""), &printer, &mut store).unwrap();
        assert_eq!(recorded.len(), MAX_LINES + 1);
        assert!(!recorded[MAX_LINES].completed);
        assert!(printer
            .events()
            .iter()
            .any(|e| e.contains(&format!("more than {MAX_LINES} lines"))));

        let long = format!("{one}{}\n{one}", "x".repeat(MAX_LINE_BYTES + 1));
        let printer = Printer::with(vec![(vec![&long], End::Exit(0))]);
        let mut store = InMemoryStore::default();
        let recorded = run_printing(&lines_spec(""), &printer, &mut store).unwrap();
        let passed: Vec<bool> = recorded.iter().map(|run| run.completed).collect();
        assert_eq!(
            passed,
            [true, false],
            "the line after the long one is not read"
        );
        assert!(printer
            .events()
            .iter()
            .any(|e| e.contains("line 2 is longer than")));
    }

    #[test]
    fn a_spec_with_lines_records_no_time_or_memory_of_the_process() {
        let lines = lines_spec("");
        let listed: Vec<&str> = RECORDED
            .iter()
            .filter(|r| r.recorded_by(&lines))
            .map(|r| r.name)
            .collect();
        assert_eq!(listed, ["completed"]);
    }

    #[test]
    fn an_interrupted_http_request_stops_the_spec_without_recording_a_failed_run() {
        struct InterruptingHttp;
        impl HttpClient for InterruptingHttp {
            fn send(&self, _: &Request, _: Duration) -> io::Result<HttpReply> {
                unreachable!("runner should call send_interruptible")
            }

            fn send_interruptible(
                &self,
                _: &Request,
                _: Duration,
                _: &dyn Fn() -> bool,
            ) -> io::Result<HttpReply> {
                Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"))
            }
        }

        let spec = Spec::parse(
            r#"
            spec = 1
            measurement = "m"
            command = ["true"]
            output = "none"
            repeat = 2
            timeout = "5s"
            [http]
            url = "http://127.0.0.1:1/work"
            "#,
        )
        .unwrap();
        let program = Scripted::with(vec![ok("")]);
        let http = InterruptingHttp;
        let runner = runner_with(&program, &http);
        let mut store = InMemoryStore::default();
        let result = runner.run(&spec, &mut store, &mut |_| {});
        assert!(matches!(result, Err(RunnerError::Interrupted)));
        assert!(store.list(&Filter::default()).unwrap().is_empty());
    }

    #[test]
    fn setup_receives_only_fixed_env_when_other_env_entries_are_parameterized() {
        let parsed = Spec::parse(
            r#"
            spec = 1
            measurement = "m"
            command = ["bench", "{model}"]
            setup = ["init"]
            timeout = "5s"
            repeat = 1
            [env]
            FIXED = "global"
            MODEL = "{model}"
            [grid]
            model = ["a"]
            "#,
        )
        .unwrap();
        let program = Scripted::with(vec![ok(""), ok(OUTPUT)]);
        let mut store = InMemoryStore::default();
        let recorded = run_all(&parsed, &program, &mut store).unwrap();
        assert_eq!(recorded.len(), 1);
        let envs = program.envs.lock().unwrap();
        assert_eq!(envs[0], vec![("FIXED".to_string(), "global".to_string())]);
        assert_eq!(
            envs[1],
            vec![
                ("FIXED".to_string(), "global".to_string()),
                ("MODEL".to_string(), "a".to_string()),
            ]
        );
    }

    #[test]
    fn cell_service_mid_cell_crash_marks_remaining_repeats_not_completed_without_running_command() {
        // First state() check happens during wait_ready (1), then before warmup (2), then before
        // repeat 1 (3), then before repeat 2 (4 -> exits with code 9).
        let parsed = Spec::parse(
            r#"
            spec = 1
            measurement = "m"
            command = ["bench"]
            timeout = "5s"
            warmup = 1
            repeat = 3
            [service]
            command = ["srv"]
            ready = "http://127.0.0.1/ready"
            ready_timeout = "5s"
            lifetime = "cell"
            "#,
        )
        .unwrap();
        let program =
            Scripted::with(vec![ok(OUTPUT), ok(OUTPUT)]).with_services(vec![Svc::ExitsAfter {
                after: 3,
                code: Some(9),
            }]);
        let mut store = InMemoryStore::default();
        let mut progress = Vec::new();
        let recorded = runner_with(&program, &FixedHttp(200))
            .run(&parsed, &mut store, &mut |line| {
                progress.push(line.to_string())
            })
            .unwrap();
        assert_eq!(program.calls.lock().unwrap().len(), 2);
        assert_eq!(
            recorded.iter().map(|r| r.completed).collect::<Vec<_>>(),
            [true, false, false]
        );
        assert!(progress[2].contains("exited with code 9 while running"));
        assert!(progress[3].contains("exited with code 9 while running"));
    }

    #[test]
    fn cell_service_failure_and_mid_cell_crash_work_with_output_lines() {
        struct LinesWithService {
            printer: Printer,
            services: Mutex<VecDeque<Svc>>,
            events: Arc<Mutex<Vec<String>>>,
        }

        impl Program for LinesWithService {
            fn execute(
                &self,
                start: &Start,
                limit: Option<Duration>,
            ) -> Result<Execution, sequester::Error> {
                self.printer.execute(start, limit)
            }

            fn execute_streaming(
                &self,
                start: &Start,
                limit: Option<Duration>,
                on_bytes: &mut dyn FnMut(&[u8]),
            ) -> Result<Execution, sequester::Error> {
                self.printer.execute_streaming(start, limit, on_bytes)
            }

            fn start(&self, start: &Start) -> Result<Box<dyn Service>, sequester::Error> {
                let words = words(start);
                let behaviour = self.services.lock().unwrap().pop_front().unwrap_or(Svc::Up);
                self.events
                    .lock()
                    .unwrap()
                    .push(format!("start {}", words.join(" ")));
                Ok(Box::new(FakeService {
                    exit: match behaviour {
                        Svc::Exits(code) => Some(code),
                        _ => None,
                    },
                    exit_after: match behaviour {
                        Svc::ExitsAfter { after, code } => Some((after, code)),
                        _ => None,
                    },
                    state_checks: 0,
                    events: self.events.clone(),
                    stopped: false,
                    unreadable: false,
                    footprint: Some(FOOTPRINT_BYTES),
                    peak_memory: Some(SERVICE_BYTES),
                }))
            }
        }

        let parsed = Spec::parse(
            r#"
            spec = 1
            measurement = "m"
            command = ["emit"]
            output = "lines"
            timeout = "5s"
            repeat = 2
            [service]
            command = ["srv"]
            ready = "http://127.0.0.1/ready"
            ready_timeout = "5s"
            lifetime = "cell"
            "#,
        )
        .unwrap();

        // Case 1: service exits before ready -> command never runs, both repeats recorded failed.
        let down = LinesWithService {
            printer: Printer::with(vec![]),
            services: Mutex::new(vec![Svc::Exits(Some(7))].into()),
            events: Arc::new(Mutex::new(Vec::new())),
        };
        let mut store = InMemoryStore::default();
        let recorded = runner_with(&down, &FixedHttp(200))
            .run(&parsed, &mut store, &mut |_| {})
            .unwrap();
        assert_eq!(recorded.len(), 2);
        assert!(recorded.iter().all(|r| !r.completed));

        // Case 2: service is ready for repeat 1, then crashes before repeat 2.
        let one = case(true);
        let crash = LinesWithService {
            printer: Printer::with(vec![(vec![&one], End::Exit(0))]),
            services: Mutex::new(
                vec![Svc::ExitsAfter {
                    after: 2,
                    code: Some(11),
                }]
                .into(),
            ),
            events: Arc::new(Mutex::new(Vec::new())),
        };
        let mut store = InMemoryStore::default();
        let recorded = runner_with(&crash, &FixedHttp(200))
            .run(&parsed, &mut store, &mut |_| {})
            .unwrap();
        assert_eq!(
            recorded.iter().map(|r| r.completed).collect::<Vec<_>>(),
            [true, false]
        );
    }

    #[test]
    fn invalid_command_json_and_duplicate_copy_observations_record_not_completed_without_aborting_batch(
    ) {
        let dup_obs = r#"{"measurement":"x","observations":[{"name":"t","kind":"number","value":1,"unit":"ms","better":"lower"},{"name":"t","kind":"number","value":2,"unit":"ms","better":"lower"}]}"#;
        let bad_cond = r#"{"measurement":"x","conditions":{"bad key":"v"},"observations":[{"name":"t","kind":"number","value":1,"unit":"ms","better":"lower"}]}"#;
        let parsed = Spec::parse(
            r#"
            spec = 1
            measurement = "m"
            command = ["bench"]
            timeout = "5s"
            repeat = 3
            "#,
        )
        .unwrap();
        let program = Scripted::with(vec![ok(dup_obs), ok(bad_cond), ok(OUTPUT)]);
        let mut store = InMemoryStore::default();
        let recorded = run_all(&parsed, &program, &mut store).unwrap();
        assert_eq!(
            recorded.iter().map(|r| r.completed).collect::<Vec<_>>(),
            [false, false, true]
        );

        // With copies, a copy with duplicate observations fails that copy instead of aborting batch.
        let copy_spec = Spec::parse(
            r#"
            spec = 1
            measurement = "m"
            command = ["bench"]
            timeout = "5s"
            repeat = 2
            copies = 2
            "#,
        )
        .unwrap();
        let program = Scripted::with(vec![ok(dup_obs), ok(OUTPUT), ok(OUTPUT), ok(OUTPUT)]);
        let mut store = InMemoryStore::default();
        let recorded = run_all(&copy_spec, &program, &mut store).unwrap();
        assert_eq!(
            recorded.iter().map(|r| r.completed).collect::<Vec<_>>(),
            [false, true]
        );
    }

    #[test]
    fn streaming_digests_hash_multi_chunk_file_into_conditions() {
        let dir = tempfile::tempdir().unwrap();
        let payload: Vec<u8> = (0..(140 * 1024)).map(|i| (i % 241) as u8).collect();
        std::fs::write(dir.path().join("blob.bin"), &payload).unwrap();
        let parsed = Spec::parse(
            r#"
            spec = 1
            measurement = "m"
            command = ["bench"]
            timeout = "5s"
            repeat = 1
            [digests]
            blob = "blob.bin"
            "#,
        )
        .unwrap();
        // Supply git failure for non-git dir by letting Scripted handle git rev-parse first.
        let program = Scripted::with(vec![
            Reply::Finished {
                stdout: "",
                code: Some(128),
                timed_out: false,
            },
            ok(OUTPUT),
        ]);
        let mut r = runner(&program);
        r.spec_dir = Some(dir.path().to_path_buf());
        let mut store = InMemoryStore::default();
        let recorded = r.run(&parsed, &mut store, &mut |_| {}).unwrap();
        let run = store.get(recorded[0].id).unwrap();
        assert_eq!(
            run.data.conditions.get("blob_sha256").map(String::as_str),
            Some(ledgerbook_spec::sha256_hex(&payload).as_str())
        );
    }

    #[test]
    fn two_phase_gate_waits_for_every_worker_before_opening() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let gate = Gate::new(3);
        let arrived = AtomicUsize::new(0);
        let ran = AtomicUsize::new(0);
        let gate = &gate;
        let arrived = &arrived;
        let ran = &ran;
        thread::scope(|scope| {
            for i in 0..3 {
                scope.spawn(move || {
                    if i == 2 {
                        thread::sleep(Duration::from_millis(20));
                    }
                    arrived.fetch_add(1, Ordering::SeqCst);
                    if gate.arrive_and_wait() {
                        ran.fetch_add(1, Ordering::SeqCst);
                    }
                });
            }
            gate.wait_all_arrived();
            assert_eq!(
                arrived.load(Ordering::SeqCst),
                3,
                "all workers must arrive before release"
            );
            gate.open(true);
        });
        assert_eq!(ran.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn cleanup_runs_after_interrupt_in_standard_and_lines_runs() {
        let standard = Spec::parse(
            r#"
            spec = 1
            measurement = "m"
            command = ["bench"]
            prepare = ["prep"]
            cleanup = ["clean"]
            timeout = "5s"
            repeat = 1
            "#,
        )
        .unwrap();
        // prepare succeeds -> command is interrupted -> cleanup still runs.
        let program = Scripted::with(vec![ok(""), Reply::Interrupted, ok("")]);
        let mut store = InMemoryStore::default();
        let err = run_all(&standard, &program, &mut store).unwrap_err();
        assert!(matches!(err, RunnerError::Interrupted));
        let called: Vec<String> = program
            .calls
            .lock()
            .unwrap()
            .iter()
            .map(|(w, _)| w[0].clone())
            .collect();
        assert_eq!(called, ["prep", "bench", "clean"]);

        let lines = Spec::parse(
            r#"
            spec = 1
            measurement = "m"
            command = ["emit"]
            output = "lines"
            prepare = ["prep"]
            cleanup = ["clean"]
            timeout = "5s"
            repeat = 1
            "#,
        )
        .unwrap();
        let printer = Printer::with(vec![(vec![], End::Interrupted)]);
        let mut store = InMemoryStore::default();
        let err = run_printing(&lines, &printer, &mut store).unwrap_err();
        assert!(matches!(err, RunnerError::Interrupted));
        assert!(
            printer.events().iter().any(|e| e == "step clean"),
            "cleanup must run after interrupted streaming command: {:?}",
            printer.events()
        );
    }

    #[test]
    fn interrupted_stops_runner_start_and_git_discovery() {
        let dir = tempfile::tempdir().unwrap();
        let parsed = Spec::parse(
            r#"
            spec = 1
            measurement = "m"
            command = ["bench"]
            timeout = "5s"
            repeat = 1
            "#,
        )
        .unwrap();
        // Git discovery returning Interrupted must propagate RunnerError::Interrupted, not be swallowed.
        let program = Scripted::with(vec![Reply::Interrupted]);
        let mut r = runner(&program);
        r.spec_dir = Some(dir.path().to_path_buf());
        let mut store = InMemoryStore::default();
        let err = r.run(&parsed, &mut store, &mut |_| {}).unwrap_err();
        assert!(matches!(err, RunnerError::Interrupted));
        assert_eq!(program.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn body_file_is_cached_across_repeats_of_a_cell() {
        struct DeletingAfterFirstHttp {
            path: std::path::PathBuf,
            calls: StdCell<usize>,
        }

        impl HttpClient for DeletingAfterFirstHttp {
            fn send(&self, request: &Request, _: Duration) -> io::Result<HttpReply> {
                assert_eq!(request.body.as_ref().unwrap().bytes, b"payload-bytes");
                let count = self.calls.get() + 1;
                self.calls.set(count);
                if count == 1 {
                    std::fs::remove_file(&self.path).unwrap();
                }
                Ok(HttpReply {
                    status: 200,
                    first_byte: Duration::from_millis(1),
                    total: Duration::from_millis(2),
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let body_path = dir.path().join("body.json");
        std::fs::write(&body_path, b"payload-bytes").unwrap();
        let parsed = Spec::parse(&format!(
            r#"
            spec = 1
            measurement = "m"
            command = ["bench"]
            output = "none"
            timeout = "5s"
            repeat = 2
            [http]
            url = "http://127.0.0.1/work"
            method = "POST"
            body_file = "{}"
            "#,
            body_path.display()
        ))
        .unwrap();
        let program = Scripted::with(vec![ok(""), ok("")]);
        let http = DeletingAfterFirstHttp {
            path: body_path,
            calls: StdCell::new(0),
        };
        let mut store = InMemoryStore::default();
        let recorded = runner_with(&program, &http)
            .run(&parsed, &mut store, &mut |_| {})
            .unwrap();
        assert_eq!(recorded.len(), 2);
        assert!(recorded.iter().all(|r| r.completed));
        assert_eq!(http.calls.get(), 2);
    }
}
