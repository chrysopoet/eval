//! Concurrent copies execution, two-phase rendezvous gate, and per-copy observation combination.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::sync::{Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ledgerbook::domain::{Direction, Observation, Value};
use ledgerbook::summary::spread;
use ledgerbook_spec::Spec;
use sequester::{Execution, Start};

use crate::assemble::{millis, number, read_execution, Printed};
use crate::catalog::{COMBINED, COPIES_PASSED, COPIES_UNIT, COPY_TIME_MAX, COPY_TIME_MEDIAN, MS};
use crate::hooks::{for_output, started, with_env};
use crate::{Runner, RunnerError};

/// What the runner records of the copies of one run, whether it passed or not.
#[derive(Default)]
pub(crate) struct Copied {
    /// The combined numbers of the copies' outputs, recorded where a command's output is.
    pub(crate) combined: Vec<Observation>,
    /// `copy_time_median`, `copy_time_max` and `copies_passed`.
    pub(crate) own: Vec<Observation>,
}

/// What the copies of one run came to: the time from their release until the last one ended,
/// `Ok(None)` when every copy passed or else the reason of each copy that did not, and what the
/// runner records of them.
pub(crate) type Copies = (Duration, Result<Option<Printed>, String>, Copied);

impl Runner<'_> {
    /// Starts `copies` copies of the command, each on a thread of its own, waits until every copy
    /// has reached the rendezvous gate, releases them together, and waits until every one has ended
    /// or been stopped at the spec's time limit (ADR dz8c). A copy that cannot be started stops the
    /// spec, as a command does; an interruption stops it too.
    pub(crate) fn run_copies(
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
    let copy_count = passing.len();
    let mut order: Vec<&str> = Vec::new();
    let mut entries: HashMap<&str, (&str, Direction, Vec<f64>)> = HashMap::new();
    let mut seen_first = HashSet::new();
    for observation in first {
        if !seen_first.insert(observation.name.as_str()) {
            continue;
        }
        if let Value::Number {
            value,
            unit,
            better,
        } = &observation.value
        {
            let mut values = Vec::with_capacity(copy_count);
            values.push(*value);
            order.push(observation.name.as_str());
            entries.insert(observation.name.as_str(), (unit.as_str(), *better, values));
        }
    }
    if entries.is_empty() {
        return Vec::new();
    }
    for (copy_index, copy) in passing.iter().enumerate().skip(1) {
        for observation in copy {
            let Some((unit, better, values)) = entries.get_mut(observation.name.as_str()) else {
                continue;
            };
            // Match first-occurrence semantics: only the first observation with this name in a
            // copy contributes; a mismatching first occurrence disqualifies the observation.
            if values.len() > copy_index {
                continue;
            }
            match &observation.value {
                Value::Number {
                    value,
                    unit: other_unit,
                    better: other_better,
                } if other_unit.as_str() == *unit && other_better == better => {
                    values.push(*value);
                }
                _ => {
                    entries.remove(observation.name.as_str());
                }
            }
        }
        entries.retain(|_, (_, _, values)| values.len() == copy_index + 1);
        if entries.is_empty() {
            return Vec::new();
        }
    }
    let mut combined = Vec::with_capacity(entries.len() * COMBINED.len());
    for name in order {
        let Some((unit, better, values)) = entries.get(name) else {
            continue;
        };
        for row in COMBINED {
            combined.push(Observation {
                name: format!("{name}{}", row.suffix),
                value: Value::Number {
                    value: (row.combine)(values),
                    unit: (*unit).to_string(),
                    better: *better,
                },
            });
        }
    }
    combined
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn two_phase_gate_waits_for_every_worker_before_opening() {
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
}
