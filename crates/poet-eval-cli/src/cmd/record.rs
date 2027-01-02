//! `record` and `run` command handlers.

use std::ffi::OsString;
use std::path::PathBuf;

use poet_eval::domain::layer_conditions;
use poet_eval::store::record;
use poet_eval_json as json;
use poet_eval_run::machine_conditions;

use crate::cmd::{interrupt_flag, measurement_system, QueryContext};
use crate::error::CliError;
use crate::render::{self, Answer};
use crate::{now_ms, parse_conditions, read_input};

pub fn record_cmd(
    ctx: &QueryContext,
    file: Option<PathBuf>,
    conditions: Vec<String>,
) -> Result<Answer, CliError> {
    // Confirm workspace resolution (without creating files) and validate flags, input JSON,
    // and domain rules before creating or opening a store.
    if ctx.db.is_none() {
        let place = poet_workspace_fs::here()?;
        let room = poet_workspace_fs::workspaces(&place);
        room.locate(&place.working_dir)?;
    }
    let from_flags = parse_conditions(&conditions)?;
    let text = read_input(file)?;
    let mut data = json::run_data_from_json(&text, now_ms()?)?;
    data.conditions = layer_conditions(machine_conditions(), data.conditions, from_flags);
    data.validate()
        .map_err(poet_eval::error::RecordError::Invalid)?;
    let mut store = ctx.open()?;
    Ok(render::recorded(
        record(&mut store, data)?,
        ctx.machine_output,
    ))
}

pub fn run_cmd(
    ctx: &QueryContext,
    conditions: Vec<String>,
    command: Vec<OsString>,
) -> Result<Answer, CliError> {
    // Flags are checked before the command starts, so a bad flag runs nothing.
    let from_flags = parse_conditions(&conditions)?;
    if command.first().is_none_or(|name| name.is_empty()) {
        return Err(CliError::Usage("run needs a program name".into()));
    }
    let mut store = ctx.open()?;
    let program = measurement_system(interrupt_flag());
    let mut data = poet_eval_run::measure(&program, &command, now_ms()?)?;
    data.conditions = layer_conditions(machine_conditions(), data.conditions, from_flags);
    let id = record(&mut store, data).map_err(|error| match error {
        poet_eval::error::RecordError::Store(e) => CliError::AfterRun(e),
        other => CliError::Record(other),
    })?;
    Ok(render::recorded(id, ctx.machine_output))
}
