//! Streaming JSON Lines (`output = "lines"`) execution and deferred line persistence.

use ledgerbook_run::LineReader;
use ledgerbook_spec::{Spec, MAX_LINES, MAX_LINE_BYTES};
use sequester::{Start, Stopped};

use crate::assemble::{read_output, Attempt};
use crate::hooks::{ended, started, with_env, CellPlan};
use crate::service::Bring;
use crate::{RecordedRun, RunContext, Runner, RunnerError};

/// A run that a command printing lines gave, held until the cell's service has stopped, so that
/// it carries the service's peak memory (ADR 23x5). `line` is the line's number, or none for a run
/// that did not pass as a whole.
pub(crate) struct Pending {
    pub(crate) repetition: u32,
    pub(crate) line: Option<usize>,
    pub(crate) attempt: Attempt,
}

impl Runner<'_> {
    /// One execution of a command that prints a run on each line (ADR dz8c): its `prepare`, the
    /// command, its `cleanup`. Each line is given to `sink` as a run as soon as sequester hands it
    /// over, and one more run that did not pass is given when the execution failed, went past a
    /// limit, printed no line, or its prepare or cleanup failed. A run that `sink` refuses stops
    /// the giving; its error is returned once the command has ended.
    pub(crate) fn run_lines(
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
    pub(crate) fn keep_pending(
        &self,
        ctx: &mut RunContext<'_>,
        plan: &CellPlan,
        found: Vec<Pending>,
        service: Option<Stopped>,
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
            recorded.push(self.keep_as(ctx, plan, attempt, repetition, line)?);
        }
        Ok(recorded)
    }
}
