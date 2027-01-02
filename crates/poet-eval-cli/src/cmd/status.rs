//! `status` and `store` command handlers.

use std::fs;

use crate::cmd::QueryContext;
use crate::error::CliError;
use crate::jobs;
use crate::render::{self, Answer};

/// How many background jobs `status` lists without `--all`.
const STATUS_JOBS: usize = 10;

pub fn store_info(ctx: &QueryContext) -> Result<Answer, CliError> {
    let (source, workspace, path) = if let Some(path) = &ctx.db {
        let resolved = std::path::absolute(path).map_err(|e| {
            CliError::io(
                format!("could not resolve store path {}", path.display()),
                e,
            )
        })?;
        ("standalone", None, resolved)
    } else {
        let place = poet_workspace_fs::here()?;
        let room = poet_workspace_fs::workspaces(&place);
        let name = room.locate(&place.working_dir)?.name;
        let path = room
            .show(name.as_str())?
            .folder
            .join(poet_eval_sqlite::PRODUCT)
            .join(poet_eval_sqlite::FILE_NAME);
        ("workspace", Some(name.to_string()), path)
    };
    Ok(render::store_info(
        source,
        workspace.as_deref(),
        &path,
        ctx.machine_output,
    ))
}

pub fn status(ctx: &QueryContext, job: Option<String>, all: bool) -> Result<Answer, CliError> {
    let (store, file) = ctx.read()?;
    let file = fs::canonicalize(&file).map_err(|e| {
        CliError::io(
            format!("could not resolve store path {}", file.display()),
            e,
        )
    })?;
    let dir = jobs::dir(&file);
    let count = |mut job: jobs::Job| -> Result<jobs::Job, CliError> {
        if let Some(batch) = &job.batch {
            let (completed, not_completed) = store.batch_counts(batch)?;
            job.completed = Some(completed);
            job.not_completed = Some(not_completed);
        }
        Ok(job)
    };
    match job {
        Some(id) => Ok(render::job(
            &count(jobs::read(&dir, &id)?)?,
            ctx.machine_output,
        )),
        None => {
            let limit = (!all).then_some(STATUS_JOBS);
            let list = jobs::list(&dir, limit)?;
            let listed = list
                .jobs
                .into_iter()
                .map(count)
                .collect::<Result<Vec<_>, _>>()?;
            if list.truncated && !ctx.machine_output {
                eprintln!(
                    "poet-eval: showing the newest {} of {} jobs; use --all to list every job",
                    listed.len(),
                    list.total
                );
            }
            Ok(render::jobs(&listed, list.truncated, ctx.machine_output))
        }
    }
}
