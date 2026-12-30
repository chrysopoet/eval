//! Output parsing, predictor execution and pairing, and `RunData` assembly.

use std::time::Duration;

use ledgerbook::domain::{Conditions, Direction, Observation, RunData, Value};
use ledgerbook::unit::convert;
use ledgerbook_run::read_run;
use ledgerbook_spec::{PredictionSpec, Spec, SpecError, VERSION};
use sequester::{Execution, Start, Stopped};

use crate::catalog::{
    check_units, reserved, BYTES, COMPLETED, HTTP_BODY_FILE, HTTP_FIRST_BYTE, HTTP_TOTAL, MIB, MS,
    PEAK_MEMORY, SERVICE_PEAK_FOOTPRINT, SERVICE_PEAK_MEMORY, SERVICE_READY, TREE_PEAK_FOOTPRINT,
    WALL_TIME,
};
use crate::copies::Copied;
use crate::hooks::{describe_timeout, CellPlan};
use crate::{HttpReply, Runner, RunnerError};

/// What a command's output gave: the observations and conditions of the run it printed, or the values
/// the spec's `[[observe]]` entries read from its JSON, with no conditions.
pub(crate) struct Printed {
    pub(crate) conditions: Conditions,
    pub(crate) observations: Vec<Observation>,
    /// The time the output gives its run, or the time it was read when it gives none.
    pub(crate) recorded_at_ms: i64,
}

/// What one attempt at a run came to. A fact that was not measured is `None`.
pub(crate) struct Attempt {
    /// The time the command took; with copies, from their release until the last one ended.
    pub(crate) elapsed: Option<Duration>,
    /// The largest resident memory of the command, in bytes.
    pub(crate) peak_memory: Option<u64>,
    /// The command's sampled process-tree footprint, in bytes, on macOS (ledgerbook ADR 23x5).
    pub(crate) tree_peak_footprint: Option<u64>,
    /// The time the service took to answer, when it was started for this run.
    pub(crate) service_ready: Option<Duration>,
    /// What the service used, when it was started for this run.
    pub(crate) service: Option<Stopped>,
    /// The request's times, when the spec names a request and it passed.
    pub(crate) http: Option<HttpReply>,
    /// What the command's output gave (`None` for a spec without a command, and with copies), when
    /// the run passed; otherwise the reason it did not.
    pub(crate) outcome: Result<Option<Printed>, String>,
    /// Each prediction's number, in the predictor's unit, or why it has none; in the spec's order.
    pub(crate) predictions: Vec<Result<f64, String>>,
    /// With copies, what the runner recorded of them, whether the run passed or not.
    pub(crate) copies: Option<Copied>,
    /// The time the run is recorded with, when it is not the time it is recorded: a line's (ADR
    /// dz8c).
    pub(crate) recorded_at_ms: Option<i64>,
}

impl Attempt {
    /// A run whose command never ran, because its service did not come up.
    pub(crate) fn not_run(reason: String, predictions: Vec<Result<f64, String>>) -> Attempt {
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
    pub(crate) fn reason(&self) -> Option<String> {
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

impl Runner<'_> {
    /// Runs each predictor of the spec, and reads its number. A predictor that fails gives the
    /// reason instead; only an interruption stops the spec.
    pub(crate) fn predict(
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

    pub(crate) fn run_data(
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
            observations.push(number(WALL_TIME, millis(elapsed), MS));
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
            observations.push(number(SERVICE_READY, millis(ready), MS));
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
            observations.push(number(HTTP_FIRST_BYTE, millis(reply.first_byte), MS));
            observations.push(number(HTTP_TOTAL, millis(reply.total), MS));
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

/// Reads what a command that ended gave: it passes when it exited 0 in time and printed a run, or,
/// with `[[observe]]`, JSON in which every pointer found a value of its kind. Otherwise the reason.
pub(crate) fn read_execution(spec: &Spec, execution: &Execution) -> Result<Printed, String> {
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
pub(crate) fn read_output(spec: &Spec, stdout: &[u8], now_ms: i64) -> Result<Printed, String> {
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

/// Reads a predictor's number from its output: JSON, with a number at the prediction's pointer.
fn read_prediction(prediction: &PredictionSpec, stdout: &[u8]) -> Result<f64, String> {
    let name = &prediction.name;
    if stdout.iter().all(|b| b.is_ascii_whitespace()) {
        return Err(format!(
            "the predictor of '{name}' printed no output (expected JSON)"
        ));
    }
    let output: serde_json::Value = serde_json::from_slice(stdout)
        .map_err(|error| format!("the predictor of '{name}' printed non-JSON output: {error}"))?;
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

pub(crate) fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

pub(crate) fn mib(bytes: u64) -> f64 {
    convert(bytes as f64, BYTES, MIB).expect("bytes convert to MiB")
}

/// A number observation the runner records, where lower is better.
pub(crate) fn number(name: &str, value: f64, unit: &str) -> Observation {
    Observation {
        name: name.to_string(),
        value: Value::Number {
            value,
            unit: unit.to_string(),
            better: Direction::LowerIsBetter,
        },
    }
}
