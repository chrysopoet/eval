//! Command dispatch and shared [`QueryContext`] for store resolution, batch resolution, and
//! empty-result explanation across command handlers.

pub mod mutate;
pub mod query;
pub mod quick;
pub mod record;
pub mod spec;
pub mod status;

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, BufRead, IsTerminal};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use poet_eval::domain::RunId;
use poet_eval::store::{Filter, ReadStore, ScanLimits};
use poet_eval::summary::{GroupSummary, Runs};
use poet_eval_sqlite::{InspectStore, SqliteStore};
use poet_proc_process::System;
use poet_workspace_fs::FsHold;

use crate::error::CliError;
use crate::render::Answer;
use crate::{
    parse_conditions, ActiveWorker, Cli, Command, FilterArgs, MeasurementAction,
    DEFAULT_MAX_MEMORY_BYTES, DEFAULT_MAX_SCAN_ROWS,
};

/// Shared execution context for CLI commands: store resolution, workspace hold lifetime, scan
/// limits, and machine-output / interactivity flags.
pub struct QueryContext {
    pub db: Option<PathBuf>,
    pub scan_limits: ScanLimits,
    pub machine_output: bool,
    pub non_interactive: bool,
    hold: RefCell<Option<FsHold>>,
}

impl QueryContext {
    pub fn new(
        db: Option<PathBuf>,
        max_scan_rows: Option<usize>,
        max_memory: Option<usize>,
        machine_output: bool,
        non_interactive: bool,
    ) -> Self {
        let scan_limits = ScanLimits {
            max_scanned_rows: match max_scan_rows {
                Some(0) => None,
                Some(limit) => Some(limit),
                None => Some(DEFAULT_MAX_SCAN_ROWS),
            },
            max_matched_rows: None,
            max_memory_bytes: match max_memory {
                Some(0) => None,
                Some(limit) => Some(limit),
                None => Some(DEFAULT_MAX_MEMORY_BYTES),
            },
        };
        Self {
            db,
            scan_limits,
            machine_output,
            non_interactive,
            hold: RefCell::new(None),
        }
    }

    pub fn read(&self) -> Result<(InspectStore, PathBuf), CliError> {
        let (file, held) = inspection_file(self.db.as_deref())?;
        *self.hold.borrow_mut() = held;
        let store = SqliteStore::inspect(&file)?;
        Ok((store, file))
    }

    pub fn open(&self) -> Result<SqliteStore, CliError> {
        let (file, held) = store_file(self.db.clone())?;
        *self.hold.borrow_mut() = held;
        Ok(SqliteStore::open(&file)?)
    }

    pub fn hold(&self, held: Option<FsHold>) {
        *self.hold.borrow_mut() = held;
    }

    pub fn resolve_batch(
        &self,
        store: &impl ReadStore,
        args: FilterArgs,
    ) -> Result<FilterArgs, CliError> {
        resolve_batch(store, args)
    }

    pub fn check_missing_batch(
        &self,
        store: &InspectStore,
        file: &Path,
        filter: &FilterArgs,
    ) -> Result<(), CliError> {
        if let Some(id) = filter.narrow.batch.as_deref().filter(|id| *id != "last") {
            if !store.contains_batch(id)? {
                let places = if self.db.is_none() {
                    batch_locations(file, id)
                } else {
                    Vec::new()
                };
                return Err(CliError::BatchMissing(id.into(), places));
            }
        }
        Ok(())
    }

    /// Why an answer is empty: a name the store does not hold is an error, with the names it does
    /// (the core's check); otherwise the filters left no run, which standard error says (ADR yufv).
    pub fn explain_empty(
        &self,
        store: &impl ReadStore,
        filter: &FilterArgs,
        observation: Option<&str>,
    ) -> Result<(), CliError> {
        let measurement = filter.measurement.as_deref().unwrap_or_default();
        poet_eval::overview::check_names(store, measurement, observation)?;
        if self.machine_output {
            return Ok(());
        }
        let what = match observation {
            Some(name) => format!("a number, flag, text or prediction of '{name}'"),
            None => "a number, flag, text or prediction".to_string(),
        };
        eprintln!("poet-eval: no run of '{measurement}' that matches the filters has {what}");
        Ok(())
    }
}

pub fn run(cli: Cli, active_worker: &mut Option<ActiveWorker>) -> Result<Answer, CliError> {
    let Cli {
        db,
        command,
        json: machine_output,
        non_interactive,
        max_scan_rows,
        max_memory,
    } = cli;
    let ctx = QueryContext::new(
        db,
        max_scan_rows,
        max_memory,
        machine_output,
        non_interactive,
    );
    match command {
        Command::Quick {
            runs,
            warmup,
            cmd_a,
            cmd_b,
        } => quick::quick(
            &ctx,
            usize::try_from(runs).unwrap_or(usize::MAX),
            usize::try_from(warmup).unwrap_or(usize::MAX),
            cmd_a,
            cmd_b,
        ),
        Command::Spec { action } => {
            spec::run(action, ctx.db.as_deref(), ctx.machine_output, active_worker)
        }
        Command::Migrate { dry_run, backup } => status::migrate(&ctx, dry_run, backup),
        Command::Store => status::store_info(&ctx),
        Command::Status { job, all } => status::status(&ctx, job, all),
        Command::Record { file, conditions } => record::record_cmd(&ctx, file, conditions),
        Command::Run {
            conditions,
            command,
        } => record::run_cmd(&ctx, conditions, command),
        Command::Schema => Ok(Answer::Json(crate::schema::document())),
        Command::Tag { tag, remove, scope } => mutate::tag(&ctx, tag, remove, scope),
        Command::Rm { scope, yes } => mutate::rm(&ctx, scope, yes),
        Command::Measurement {
            action: MeasurementAction::List { filter, compact },
        } => query::measurement_list(&ctx, filter, compact),
        Command::List { filter, limit, all } => query::list(&ctx, filter, limit, all),
        Command::Show { id } => query::show(&ctx, id),
        Command::Report {
            observation,
            baseline,
            markdown,
            filter,
            include_failed,
        } => query::report(
            &ctx,
            observation,
            baseline,
            markdown,
            filter,
            include_failed,
        ),
        Command::Summary {
            observation,
            filter,
            include_failed,
            require_completed,
            require_coverage,
            expect_group,
            require_one_value,
            require_median_at_most,
        } => query::summary(
            &ctx,
            observation,
            filter,
            include_failed,
            require_completed,
            require_coverage,
            expect_group,
            require_one_value,
            require_median_at_most,
        ),
        Command::Compare {
            observation,
            a,
            b,
            filter,
            include_failed,
            require_better,
            require_not_worse,
            tolerance,
            pair_by,
            pair_coverage,
        } => query::compare(
            &ctx,
            observation,
            a,
            b,
            filter,
            include_failed,
            require_better,
            require_not_worse,
            tolerance,
            pair_by,
            pair_coverage,
        ),
    }
}

/// Inspection does not initialize a missing product directory or database.
pub fn inspection_file(asked_for: Option<&Path>) -> Result<(PathBuf, Option<FsHold>), CliError> {
    if let Some(path) = asked_for {
        return Ok((path.to_owned(), None));
    }
    let place = poet_workspace_fs::here()?;
    let room = poet_workspace_fs::workroom(&place);
    match poet_eval_sqlite::locate_existing_store(&room, &place.working_dir)? {
        Ok(found) => Ok((found.file, Some(found.hold))),
        Err(file) => Err(poet_eval::error::StoreError::Unreachable(format!(
            "no readable store at {}",
            file.display()
        ))
        .into()),
    }
}

pub fn batch_locations(local: &Path, id: &str) -> Vec<(String, String)> {
    let Ok(place) = poet_workspace_fs::here() else {
        return vec![];
    };
    let Ok(entries) = poet_workspace_fs::workroom(&place).list() else {
        return vec![];
    };
    entries
        .into_iter()
        .filter_map(|entry| {
            let file = entry
                .folder
                .join(poet_eval_sqlite::PRODUCT)
                .join(poet_eval_sqlite::FILE_NAME);
            if file == local || !file.is_file() {
                return None;
            }
            SqliteStore::inspect(&file)
                .ok()?
                .contains_batch(id)
                .ok()?
                .then(|| {
                    (
                        entry.workspace.name.to_string(),
                        entry.workspace.dir.display().to_string(),
                    )
                })
        })
        .collect()
}

pub fn store_file(asked_for: Option<PathBuf>) -> Result<(PathBuf, Option<FsHold>), CliError> {
    let (path, hold) = match asked_for {
        Some(path) => (path, None),
        None => {
            let place = poet_workspace_fs::here()?;
            let room = poet_workspace_fs::workroom(&place);
            let found = poet_eval_sqlite::locate_store(&room, &place.working_dir)?;
            (found.file, Some(found.hold))
        }
    };
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(CliError::DataDir)?;
    }
    Ok((path, hold))
}

pub fn filter_from(args: &FilterArgs) -> Result<Filter, CliError> {
    let narrow = &args.narrow;
    let mut conditions = parse_conditions(&narrow.conditions)?;
    if let Some(batch) = &narrow.batch {
        if conditions
            .insert(poet_eval::workflow::BATCH.to_string(), batch.clone())
            .is_some()
        {
            return Err(CliError::Usage(
                "choose either --batch or --condition batch=...".into(),
            ));
        }
    }
    let group = (args.groups.len() == 1).then(|| args.groups[0].clone());
    Ok(Filter {
        measurement: args.measurement.clone(),
        group,
        conditions,
        limit: None,
        without_tags: narrow.without_tags.clone(),
    })
}

/// The filter with `--batch last` replaced by the batch of the newest run that the rest of the
/// filter selects (the core's rule).
pub fn resolve_batch(store: &impl ReadStore, mut args: FilterArgs) -> Result<FilterArgs, CliError> {
    filter_from(&args)?;
    if args.narrow.batch.as_deref() == Some("last") {
        let mut without = args.clone();
        without.narrow.batch = None;
        let query = filter_from(&without)?;
        let latest = if args.groups.len() > 1 {
            let group_set: BTreeSet<&str> = args.groups.iter().map(String::as_str).collect();
            let mut newest: Option<((i64, RunId), String)> = None;
            store.scan(&query, &mut |run| {
                if !group_set.contains(run.group_key().as_ref()) {
                    return;
                }
                if let Some(batch) = run.data.conditions.get(poet_eval::workflow::BATCH) {
                    let at = (run.data.recorded_at_ms, run.id);
                    if newest.as_ref().is_none_or(|(best, _)| at > *best) {
                        newest = Some((at, batch.clone()));
                    }
                }
            })?;
            newest.map(|(_, batch)| batch)
        } else {
            store.latest_batch(&query)?
        };
        args.narrow.batch = Some(latest.ok_or(CliError::NoBatch)?);
    }
    Ok(args)
}

/// Asks, on a terminal, for the number of runs to be typed. Without a terminal nothing is asked,
/// and nothing is confirmed.
pub fn confirmed(count: usize) -> Result<bool, CliError> {
    if !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
        return Ok(false);
    }
    eprint!("poet-eval: type {count} to remove {count} runs: ");
    let mut answer = String::new();
    io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|e| CliError::io("could not read confirmation from standard input", e))?;
    Ok(answer.trim() == count.to_string())
}

pub fn which_runs(include_failed: bool) -> Runs {
    if include_failed {
        Runs::All
    } else {
        Runs::Completed
    }
}

/// Whether a group has any figures of its observation.
pub fn has_figures(group: &GroupSummary) -> bool {
    group.number.is_some()
        || group.predicted.is_some()
        || group.flags.is_some()
        || group.texts.is_some()
}

/// The measurement keeps each launching thread alive while it owns a child.
/// The detached job worker itself must survive the CLI that submitted it.
pub fn measurement_system(interrupted: Arc<AtomicBool>) -> System {
    let system = System::new(interrupted);
    #[cfg(target_os = "linux")]
    let system = system.kill_on_parent_exit();
    system
}

/// A flag that is set when the user interrupts with Ctrl-C (or the process is asked to end). The
/// commands that start programs watch it, stop what they started, and exit 130 (ADR 23x5).
pub fn interrupt_flag() -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    let set = flag.clone();
    if let Err(error) = ctrlc::set_handler(move || set.store(true, Ordering::SeqCst)) {
        eprintln!(
            "poet-eval: warning: Ctrl-C cannot be handled ({error}); an interrupt may leave a started program running"
        );
    }
    flag
}
