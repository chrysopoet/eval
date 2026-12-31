//! Zero-config quick A/B comparison (`poet-eval quick`).
//!
//! Runs two shell commands `runs` times each (interleaved after optional warmups), measures
//! wall-clock duration in milliseconds through `poet-proc`, and compares them with the exact
//! Mann-Whitney U test — requiring no TOML spec, workspace, or database.

use std::ffi::OsString;

use poet_eval::domain::{Conditions, Direction, Observation, Run, RunData, RunId, Value};
use poet_eval::summary::{self, Runs};
use poet_eval_run::MeasureError;
use poet_proc::{Program, Start, Stderr, Stdout};

use crate::cmd::{interrupt_flag, measurement_system, QueryContext};
use crate::error::CliError;
use crate::now_ms;
use crate::render::{self, Answer};

const OBSERVATION: &str = "wall_time";
const MAX_LABEL_LEN: usize = 64;

pub fn quick(
    ctx: &QueryContext,
    runs: usize,
    warmup: usize,
    cmd_a: String,
    cmd_b: String,
) -> Result<Answer, CliError> {
    if cmd_a.trim().is_empty() || cmd_b.trim().is_empty() {
        return Err(CliError::Usage("quick needs two non-empty commands".into()));
    }

    let (label_a, label_b) = group_labels(&cmd_a, &cmd_b);
    let program = measurement_system(interrupt_flag());

    let start_a = shell_start(&cmd_a)?;
    let start_b = shell_start(&cmd_b)?;

    for _ in 0..warmup {
        run_once(&program, &start_a)?;
        run_once(&program, &start_b)?;
    }

    let mut recorded = Vec::with_capacity(runs * 2);
    let mut next_id = 1i64;
    for _ in 0..runs {
        let ms_a = run_once(&program, &start_a)?;
        recorded.push(make_run(next_id, &label_a, ms_a, now_ms()?));
        next_id += 1;

        let ms_b = run_once(&program, &start_b)?;
        recorded.push(make_run(next_id, &label_b, ms_b, now_ms()?));
        next_id += 1;
    }

    let groups = summary::summarise(&recorded, OBSERVATION, Runs::Completed)?;
    let group_a = groups
        .iter()
        .find(|g| g.key == label_a)
        .ok_or_else(|| CliError::NoFigures(label_a.clone(), 0))?;
    let group_b = groups
        .iter()
        .find(|g| g.key == label_b)
        .ok_or_else(|| CliError::NoFigures(label_b.clone(), 0))?;
    let compared = summary::compare_groups(OBSERVATION, group_a, group_b)?;
    Ok(render::comparison(
        OBSERVATION,
        group_a,
        group_b,
        &compared,
        ctx.machine_output,
    ))
}

fn group_labels(cmd_a: &str, cmd_b: &str) -> (String, String) {
    let a = cmd_a.trim();
    let b = cmd_b.trim();
    if a != b
        && a.len() <= MAX_LABEL_LEN
        && b.len() <= MAX_LABEL_LEN
        && !a.contains(['\n', '\r'])
        && !b.contains(['\n', '\r'])
    {
        (a.to_string(), b.to_string())
    } else {
        ("a".to_string(), "b".to_string())
    }
}

fn shell_start(cmd: &str) -> Result<Start, CliError> {
    #[cfg(unix)]
    let argv: Vec<OsString> = vec!["sh".into(), "-c".into(), cmd.into()];
    #[cfg(windows)]
    let argv: Vec<OsString> = vec!["cmd".into(), "/C".into(), cmd.into()];
    Start::from_argv(&argv)
        .map(|start| start.stdout(Stdout::Discard).stderr(Stderr::Tail))
        .map_err(|error| CliError::Measure(MeasureError::NotStarted(error)))
}

fn run_once(program: &impl Program, start: &Start) -> Result<f64, CliError> {
    match program.execute(start, None) {
        Ok(execution) => {
            if execution.code != Some(0) {
                if !execution.stderr_tail.is_empty() {
                    let tail = String::from_utf8_lossy(&execution.stderr_tail);
                    let tail = tail.trim_end();
                    if !tail.is_empty() {
                        eprintln!("{tail}");
                    }
                }
                return Err(CliError::Measure(MeasureError::Failed {
                    code: execution.code,
                }));
            }
            Ok(execution.elapsed.as_secs_f64() * 1000.0)
        }
        Err(poet_proc::Error::Interrupted) => Err(CliError::Measure(MeasureError::Interrupted)),
        Err(error) => Err(CliError::Measure(MeasureError::NotStarted(error))),
    }
}

fn make_run(id: i64, group: &str, wall_ms: f64, recorded_at_ms: i64) -> Run {
    Run {
        id: RunId(id),
        data: RunData {
            measurement: "quick".into(),
            group: Some(group.into()),
            recorded_at_ms,
            conditions: Conditions::new(),
            observations: vec![Observation {
                name: OBSERVATION.into(),
                value: Value::Number {
                    value: wall_ms,
                    unit: "ms".into(),
                    better: Direction::LowerIsBetter,
                },
            }],
            raw: None,
        },
    }
}
