//! The runner of poet-eval (ADR dz8c, ADR 23x5). It runs every cell of a spec through the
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
//! each, and each line is recorded as a run of its own as soon as poet-proc hands it over, so a
//! command that is stopped keeps the runs it printed. An execution that fails adds one run that did
//! not pass. Such runs have no `wall_time` or `peak_memory`, which belong to the process.
//!
//! ADR yufv: a spec's `setup` runs once before the first run, its `prepare` before every run and
//! its `cleanup` after every run, none of them timed; its `env` is given to the command and to
//! those steps; its runs go cell by cell, round by round, or shuffled by a seed; and every run
//! records its batch, its order, and the conditions read at the start (the source's commit, the
//! spec's `conditions_from` and `digests`).

// Every public item is documented: a product that depends on poet-eval reads this API in rustdoc.
#![warn(missing_docs)]

mod assemble;
mod catalog;
mod copies;
mod hooks;
mod lines;
pub mod llm;
mod service;

use std::fmt;
use std::io;
use std::time::Duration;

use poet_eval::domain::{Conditions, RunId};
use poet_eval::error::RecordError;
use poet_eval::store::{record, RunStore};
use poet_eval::workflow::{run_order, Order};
use poet_eval_spec::{Lifetime, Spec, SpecError, SpecOrder};
use poet_proc::{Program, Start, Stopped};

use crate::assemble::{read_execution, Attempt};
use crate::hooks::{for_output, started, with_env, CellPlan, Shared};
use crate::lines::Pending;
use crate::service::{check_cell_service, stop, Bring};

pub use crate::catalog::{check, Combined, CopiesRule, Recorded, COMBINED, RECORDED};
pub use crate::hooks::MAX_BODY_FILE;
/// The method of the request the [`HttpClient`] port sends, as the spec gives it.
pub use poet_eval_spec::Method;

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
    NotStarted(poet_proc::Error),
    /// The service program could not be started, or its state or its memory could not be read.
    ServiceNotStarted(poet_proc::Error),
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
/// adapter is `poet-eval-http`; tests use a fake.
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

    /// Sends `request` for at most `limit` and invokes `on_chunk(bytes, elapsed)` for each
    /// response body chunk as it arrives, where `elapsed` is measured from sending the request.
    ///
    /// Used by streaming LLM observers to record true time-to-first-token (first non-empty delta)
    /// and extract server usage statistics without buffering unbounded response bodies.
    fn send_streaming(
        &self,
        _request: &Request,
        _limit: Duration,
        _on_chunk: &mut dyn FnMut(&[u8], Duration) -> io::Result<()>,
    ) -> io::Result<HttpReply> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "streaming HTTP responses are not supported by this client",
        ))
    }
}

/// Runs specs. The caller provides the ports, the clock, the conditions every run has (such as the
/// operating system), and the spec's identity.
pub struct Runner<'a> {
    /// How programs and services are started. It is shared by the threads of a run's copies.
    pub program: &'a (dyn Program + Sync),
    /// The time in milliseconds since 1970, for each run.
    pub clock: &'a dyn Fn() -> i64,
    /// The conditions of the machine, as `machine_conditions` of `poet-eval-run` gives them.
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

/// Shared execution context passed across recording and progress helpers for one spec run.
pub(crate) struct RunContext<'a> {
    pub(crate) spec: &'a Spec,
    pub(crate) shared: &'a Shared,
    pub(crate) store: &'a mut dyn RunStore,
    pub(crate) progress: &'a mut dyn FnMut(&str),
    pub(crate) total: usize,
}

/// Where completed attempts and streamed lines go during a repeat: straight to the store, or held
/// until a cell-lifetime service stops and reports its peak memory.
enum RepeatSink<'a> {
    Immediate(&'a mut Vec<RecordedRun>),
    Deferred {
        attempts: &'a mut Vec<(u32, Attempt)>,
        lines: &'a mut Vec<Pending>,
    },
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
        let shared = self.start(spec, order, progress)?;
        let mut ctx = RunContext {
            spec,
            shared: &shared,
            store,
            progress,
            total,
        };
        let mut recorded = Vec::new();
        if order == Order::Cells {
            for plan in &mut plans {
                // With a cell lifetime the service is up for the whole cell. Its runs are recorded
                // after it has stopped, so that each carries the service's peak memory (ADR 23x5).
                let label = cell_label(plan, ctx.total);
                let mut service = match spec.service.as_ref().map(|service| service.lifetime) {
                    Some(Lifetime::Cell) => {
                        Some(self.bring_up(spec, plan, &label, ctx.progress)?)
                    }
                    _ => None,
                };
                for warmup in 1..=spec.warmup {
                    check_cell_service(&mut service)?;
                    self.execute_warmup(&mut ctx, plan, service.as_ref(), warmup)?;
                }
                let deferred = matches!(service, Some(Bring::Up(_)) | Some(Bring::Down { .. }));
                let mut attempts = Vec::new();
                let mut found = Vec::new();
                let mut failure = None;
                for repetition in 1..=spec.repeat {
                    if let Err(error) = check_cell_service(&mut service) {
                        failure = Some(error);
                        break;
                    }
                    let mut sink = if deferred {
                        RepeatSink::Deferred {
                            attempts: &mut attempts,
                            lines: &mut found,
                        }
                    } else {
                        RepeatSink::Immediate(&mut recorded)
                    };
                    if let Err(error) =
                        self.execute_repeat(&mut ctx, plan, service.as_ref(), repetition, &mut sink)
                    {
                        failure = Some(error);
                        break;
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
                    recorded.push(self.keep_as(&mut ctx, plan, attempt, repetition, None)?);
                }
                recorded.extend(self.keep_pending(&mut ctx, plan, found, stopped)?);
                if let Some(error) = failure {
                    return Err(error);
                }
            }
            return Ok(recorded);
        }
        // Round by round (ADR yufv): the warm-up rounds, then the recorded ones. A service lives for
        // one run here, since a spec with a cell's service needs the cells order.
        for (index, warmup) in run_order(plans.len(), spec.warmup, order) {
            self.execute_warmup(&mut ctx, &mut plans[index], None, warmup)?;
        }
        for (index, repetition) in run_order(plans.len(), spec.repeat, order) {
            self.execute_repeat(
                &mut ctx,
                &mut plans[index],
                None,
                repetition,
                &mut RepeatSink::Immediate(&mut recorded),
            )?;
        }
        Ok(recorded)
    }

    fn execute_warmup(
        &self,
        ctx: &mut RunContext<'_>,
        plan: &mut CellPlan,
        service: Option<&Bring>,
        warmup: u32,
    ) -> Result<(), RunnerError> {
        let spec = ctx.spec;
        let label = cell_label(plan, ctx.total);
        let failure = if spec.has_lines() {
            let mut first_failure = None;
            self.run_lines(spec, plan, service, 0, &mut |pending| {
                if first_failure.is_none() {
                    first_failure = pending.attempt.reason();
                }
                Ok(())
            })?;
            first_failure
        } else {
            let attempt = self.go_steps(spec, plan, service, &label, ctx.progress)?;
            attempt.reason()
        };
        match failure {
            None => (ctx.progress)(&format!("{label} warm-up {warmup}/{}", spec.warmup)),
            Some(reason) => (ctx.progress)(&format!(
                "{label} warm-up {warmup}/{}: not completed ({reason})",
                spec.warmup
            )),
        }
        Ok(())
    }

    fn execute_repeat(
        &self,
        ctx: &mut RunContext<'_>,
        plan: &mut CellPlan,
        service: Option<&Bring>,
        repetition: u32,
        sink: &mut RepeatSink<'_>,
    ) -> Result<(), RunnerError> {
        let spec = ctx.spec;
        if spec.has_lines() {
            return match sink {
                RepeatSink::Deferred { lines, .. } => {
                    self.run_lines(spec, plan, service, repetition, &mut |pending| {
                        lines.push(pending);
                        Ok(())
                    })
                }
                RepeatSink::Immediate(recorded) => {
                    self.run_lines(spec, plan, service, repetition, &mut |pending| {
                        recorded.extend(self.keep_pending(ctx, plan, vec![pending], None)?);
                        Ok(())
                    })
                }
            };
        }
        let label = cell_label(plan, ctx.total);
        let attempt = self.go_steps(spec, plan, service, &label, ctx.progress)?;
        match sink {
            RepeatSink::Immediate(recorded) => {
                recorded.push(self.keep_as(ctx, plan, attempt, repetition, None)?);
            }
            RepeatSink::Deferred { attempts, .. } => {
                attempts.push((repetition, attempt));
            }
        }
        Ok(())
    }

    /// Records one attempt and reports it, as the run of `line` when it is one (ADR dz8c).
    pub(crate) fn keep_as(
        &self,
        ctx: &mut RunContext<'_>,
        plan: &CellPlan,
        attempt: Attempt,
        repetition: u32,
        line: Option<usize>,
    ) -> Result<RecordedRun, RunnerError> {
        let reason = attempt.reason();
        let passed = reason.is_none();
        let mut data = self.run_data(ctx.spec, plan, attempt)?;
        for (key, value) in &ctx.shared.conditions {
            data.conditions
                .entry(key.clone())
                .or_insert_with(|| value.clone());
        }
        let id = record(ctx.store, data).map_err(RunnerError::Record)?;
        let line = line.map(|line| format!(" line {line}")).unwrap_or_default();
        let label = cell_label(plan, ctx.total);
        (ctx.progress)(&format!(
            "{label} run {repetition}/{}{line}: {} recorded as {}",
            ctx.spec.repeat,
            match &reason {
                None => "completed".to_string(),
                Some(reason) => format!("not completed ({reason})"),
            },
            id.0
        ));
        Ok(RecordedRun {
            id,
            cell: plan.position,
            completed: passed,
        })
    }

    /// One attempt with the spec's untimed steps around it (ADR yufv): its `prepare`, which must
    /// succeed for the command to run, then the attempt, then its `cleanup`, whatever came of it.
    fn go_steps(
        &self,
        spec: &Spec,
        plan: &mut CellPlan,
        shared: Option<&Bring>,
        label: &str,
        progress: &mut dyn FnMut(&str),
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
            None => self.go(spec, plan, shared, label, progress),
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

    /// One attempt: the predictors, then the run. With a run lifetime the service is started before
    /// the command and stopped after the request, and its peak memory is read as it stops.
    fn go(
        &self,
        spec: &Spec,
        plan: &mut CellPlan,
        shared: Option<&Bring>,
        label: &str,
        progress: &mut dyn FnMut(&str),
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
        match self.bring_up(spec, plan, label, progress)? {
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
                let (wall, outcome, copied) = self.run_copies(spec, argv, copies, &plan.env)?;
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
}

fn cell_label(plan: &CellPlan, total: usize) -> String {
    match plan.group.as_deref() {
        Some(group) => format!("cell {}/{total} ({group})", plan.position),
        None => format!("cell {}/{total}", plan.position),
    }
}
