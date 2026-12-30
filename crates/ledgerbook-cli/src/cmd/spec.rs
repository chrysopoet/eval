//! `spec check` and `spec run` command handlers.

use std::collections::VecDeque;
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use ledgerbook_run::{machine_conditions, machine_details};
use ledgerbook_runner::{Runner, RunnerError};
use ledgerbook_spec::{sha256_hex, Spec, SpecError};
use ledgerbook_sqlite::SqliteStore;

use crate::cmd::{interrupt_flag, measurement_system, store_file};
use crate::error::CliError;
use crate::jobs;
use crate::render::{self, Answer};
use crate::{now_ms, ActiveWorker, SpecAction};

/// How long the runner waits between two requests to a service's `ready` URL.
const READY_POLL: Duration = Duration::from_millis(100);

/// Reads a spec file, checks it, and returns it with its text (which identifies it in the store).
/// The runner checks what the spec says of the observations it records, so `spec check` refuses
/// what `spec run` would.
fn load_spec(file: &Path) -> Result<(Spec, String), CliError> {
    let text = fs::read_to_string(file)
        .map_err(|error| CliError::SpecUnreadable(file.display().to_string(), error))?;
    let spec = Spec::parse(&text)?;
    ledgerbook_runner::check(&spec)?;
    Ok((spec, text))
}

pub fn run(
    action: SpecAction,
    db: Option<&Path>,
    machine_output: bool,
    active_worker: &mut Option<ActiveWorker>,
) -> Result<Answer, CliError> {
    match action {
        SpecAction::Check { file, cell } => {
            let (spec, text) = load_spec(&file)?;
            let described = spec
                .cells_named(&cell)?
                .iter()
                .map(|(position, cell)| Ok((*position, spec.describe(cell)?)))
                .collect::<Result<Vec<_>, SpecError>>()?;
            let cwd = std::env::current_dir()
                .map_err(|e| CliError::io("could not determine working directory", e))?;
            Ok(render::spec_checked(
                &spec,
                &sha256_hex(text.as_bytes()),
                &cwd,
                described,
                machine_output,
            ))
        }
        SpecAction::Run {
            file,
            background: true,
            cell,
            ..
        } => {
            let (spec, text) = load_spec(&file)?;
            spec.cells_named(&cell)?;
            let (store, _hold) = store_file(db.map(Path::to_path_buf))?;
            drop(SqliteStore::open(&store)?);
            let job = jobs::start(
                &store,
                &file,
                &cell,
                &sha256_hex(text.as_bytes()),
                db.is_none(),
            )?;
            Ok(render::job_started(&job, machine_output))
        }
        SpecAction::Run {
            file,
            background: false,
            cell,
            worker_id,
        } => {
            let (spec, text) = load_spec(&file)?;
            // A name no cell has is refused before the batch is announced.
            spec.cells_named(&cell)?;
            let (path, hold) = store_file(db.map(Path::to_path_buf))?;
            let mut store = SqliteStore::open(&path)?;
            let revision = sha256_hex(text.as_bytes());
            let _local_hold = if let Some(id) = worker_id.as_deref() {
                let acquired =
                    jobs::Worker::acquire(id, &path, &file, &cell, &revision, db.is_none())?;
                *active_worker = Some(ActiveWorker {
                    worker: acquired,
                    _hold: hold,
                });
                None
            } else {
                hold
            };
            // The clock is read once here, so a clock that cannot be read is reported, not hidden.
            now_ms()?;
            let clock = || now_ms().unwrap_or_default();
            let interrupted = interrupt_flag();
            let program = measurement_system(interrupted.clone());
            let is_interrupted = || interrupted.load(Ordering::SeqCst);
            let mut machine = machine_conditions();
            machine.extend(machine_details(&program));
            let started = now_ms()?;
            let candidate = jobs::new_batch(started);
            let batch = store.reserve_batch(started, &candidate)?;
            let seed = candidate.seed;
            let spec_dir = fs::canonicalize(&file)
                .ok()
                .and_then(|path| path.parent().map(Path::to_path_buf));
            let http = ledgerbook_http::Client::new();
            let runner = Runner {
                program: &program,
                clock: &clock,
                machine,
                spec_sha256: revision,
                http: &http,
                poll: READY_POLL,
                interrupted: &is_interrupted,
                batch: batch.clone(),
                seed,
                spec_dir,
            };
            if !machine_output {
                eprintln!("batch {batch}");
            }
            if let Some(active) = active_worker.as_ref() {
                active
                    .worker
                    .batch(&batch)
                    .map_err(|e| CliError::io("could not publish job batch", e))?;
            }
            let mut progress = VecDeque::new();
            let recorded = runner
                .run_cells(&spec, &cell, &mut store, &mut |line| {
                    if machine_output {
                        if progress.len() == 16 {
                            progress.pop_front();
                        }
                        progress.push_back(line.chars().take(1024).collect::<String>());
                    } else {
                        eprintln!("{line}");
                    }
                })
                .map_err(runner_error)?;
            let mut result = render::spec_run(&recorded, &batch, machine_output);
            if let Answer::Json(json) = &mut result {
                json["progress_tail"] = serde_json::json!(progress);
            }
            Ok(result)
        }
    }
}

fn runner_error(error: RunnerError) -> CliError {
    match error {
        RunnerError::Spec(error) => CliError::Spec(error),
        RunnerError::NotStarted(error) => {
            CliError::Measure(ledgerbook_run::MeasureError::NotStarted(error))
        }
        RunnerError::ServiceNotStarted(error) => CliError::ServiceNotStarted(error),
        RunnerError::Record(error) => CliError::Record(error),
        RunnerError::SetupFailed(reason) => CliError::SetupFailed(reason),
        RunnerError::Interrupted => CliError::Measure(ledgerbook_run::MeasureError::Interrupted),
    }
}
