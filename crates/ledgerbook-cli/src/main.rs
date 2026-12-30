//! The `ledgerbook` command: records runs, lists and shows them, and summarises and compares groups.
//! It follows the command-line rules of principle 0005: results on standard output, everything else
//! on standard error, and `--json` for scripts.

mod error;
mod jobs;
mod mutation;
mod output;
mod schema;
mod selection;
mod verdict;

use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::{Args, Parser, Subcommand};
use ledgerbook::domain::{layer_conditions, Conditions, Run, RunId};
use ledgerbook::error::SummaryError;
use ledgerbook::store::{record, Filter, ReadStore, RunStore, ScanLimits, ScanStats};
use ledgerbook::summary::{self, GroupSummary, Runs, Side};
use ledgerbook_json as json;
use ledgerbook_run::{machine_conditions, machine_details};
use ledgerbook_runner::{Runner, RunnerError};
use ledgerbook_spec::{sha256_hex, Spec, SpecError};
use ledgerbook_sqlite::{InspectStore, SqliteStore};
use sequester_process::System;

use error::CliError;
use output::Answer;
use workroom_fs::FsHold;

/// The exit code when standard output is closed before everything was written (principle 0005).
const EXIT_OUTPUT_CLOSED: u8 = 141;
/// How many jobs `status` lists without `--all`: the newest.
const STATUS_JOBS: usize = 10;
/// Default maximum candidate rows a read command may scan before refusing (0 disables).
const DEFAULT_MAX_SCAN_ROWS: usize = 5_000_000;
/// Default maximum approximate heap memory a read command may retain (256 MiB; 0 disables).
const DEFAULT_MAX_MEMORY_BYTES: usize = 256 * 1024 * 1024;

/// The root help ends with this: what the product is for, and how to start. A test checks that each
/// command in it is a real command, so it cannot go stale unseen.
const START_HERE: &str =
    "Start here: a measurement is a spec, a TOML file with a command, a grid of parameters
and the runs per cell. Every run is kept, with its conditions.

  workroom init --name NAME                      one workspace for each project
  ledgerbook spec check bench.toml               list the cells; runs nothing
  ledgerbook spec run bench.toml                 run every cell and record every run
  ledgerbook measurement list                    what the store holds: names to read back
  ledgerbook summary --measurement M             the spread of every observation, by group
  ledgerbook compare --measurement M --observation OBSERVATION --a GROUP --b GROUP
  ledgerbook report --measurement M --observation OBSERVATION --batch last --markdown

`ledgerbook schema` prints the formats (a spec, a run, every --json output, the error
codes) and the observations that every spec run records.";

#[derive(Parser)]
#[command(
    name = "ledgerbook",
    version,
    about = "Record, keep and compare measurements",
    after_help = START_HERE
)]
struct Cli {
    /// The store file. By default: ~/.chrysopoet/workspaces/<workspace>/ledgerbook/ledgerbook.db, for
    /// the workspace this directory belongs to. Create a workspace with `workroom init`.
    #[arg(long, global = true, env = "LEDGERBOOK_DB")]
    db: Option<PathBuf>,
    /// Print the result, or the error, as JSON.
    #[arg(long, global = true)]
    json: bool,
    /// Refuse any operation requiring terminal confirmation unless --yes was supplied.
    #[arg(long, global = true)]
    non_interactive: bool,
    /// Maximum candidate rows a read command may scan before refusing (0 for unlimited).
    #[arg(
        long,
        global = true,
        env = "LEDGERBOOK_MAX_SCAN_ROWS",
        value_name = "ROWS"
    )]
    max_scan_rows: Option<usize>,
    /// Maximum approximate memory a read command may retain, such as 256MiB or 64KiB (0 for unlimited).
    #[arg(long, global = true, env = "LEDGERBOOK_MAX_MEMORY", value_name = "SIZE", value_parser = parse_memory_limit)]
    max_memory: Option<usize>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show the selected store path and source without creating a database or running work.
    Store,
    /// Upgrade an older store file transactionally to the current SQLite schema with a 0o600 backup.
    Migrate {
        /// Preview the migration without modifying the store or creating a backup.
        #[arg(long)]
        dry_run: bool,
        /// Path for the 0o600 pre-migration backup snapshot (defaults to `<db>.v<from>.bak`).
        #[arg(long, value_name = "PATH")]
        backup: Option<PathBuf>,
    },
    /// Record one run from JSON, read from a file or from standard input.
    ///
    /// The format is in `ledgerbook schema`, under input.run.
    Record {
        /// The JSON file with the run. Standard input when omitted.
        #[arg(long)]
        file: Option<PathBuf>,
        /// A condition as KEY=VALUE. It overrides the run's own conditions.
        #[arg(long = "condition", value_name = "KEY=VALUE")]
        conditions: Vec<String>,
    },
    /// Run a command that prints one run as JSON, and record that run.
    ///
    /// Write the command after `--`. It prints the run on standard output, in the format `record`
    /// reads (`ledgerbook schema`, under input.run); its standard error is shown. Nothing is
    /// recorded if it fails. The program is recorded, not its arguments.
    Run {
        /// A condition as KEY=VALUE. It overrides the run's own conditions.
        #[arg(long = "condition", value_name = "KEY=VALUE")]
        conditions: Vec<String>,
        /// The program and its arguments.
        #[arg(last = true, required = true, value_name = "COMMAND")]
        command: Vec<std::ffi::OsString>,
    },
    /// Check and run specs: TOML files with a command, a grid and the runs per cell.
    ///
    /// The format is in `ledgerbook schema`, under input.spec.
    Spec {
        #[command(subcommand)]
        action: SpecAction,
    },
    /// What the store holds: its measurements, with their observations, groups and batches.
    Measurement {
        #[command(subcommand)]
        action: MeasurementAction,
    },
    /// Print the JSON Schema of every input and every --json output, and the error codes.
    ///
    /// Always JSON, so a script or a model can read the interface from the program itself.
    Schema,
    /// List runs, the newest 1000 unless --limit or --all says otherwise.
    ///
    /// When runs are left out, the standard error says so, and with --json `truncated` is true.
    List {
        #[command(flatten)]
        filter: ListFilter,
        /// List at most this many runs: the newest that match, oldest first.
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
        limit: Option<u64>,
        /// List every run that matches, however many there are. All of them are held in memory.
        #[arg(long, conflicts_with = "limit")]
        all: bool,
    },
    /// Show one run.
    Show {
        /// The run's id, as `record` and `list` print it.
        id: i64,
    },
    /// The spread of each group, for every observation of a measurement or for one.
    ///
    /// A name the store does not hold is refused with the names it does (`ledgerbook measurement
    /// list` shows them all).
    Summary {
        /// Only this observation. Without it, every observation. A text observation is counted:
        /// each value, with the runs that gave it.
        #[arg(long)]
        observation: Option<String>,
        #[command(flatten)]
        filter: SummaryFilter,
        /// Read every run, including those that failed (`completed` false). Without it, failed runs are
        /// left out of every observation but `completed`, and each group says how many (`not_completed`).
        #[arg(long)]
        include_failed: bool,
        /// Exit 3 unless at least one run is read and none failed (`completed` false). A run with no
        /// `completed` observation counts as completed. The summary is printed either way.
        #[arg(long)]
        require_completed: bool,
        /// Require explicit completion and this observation on every selected run, repeatable.
        #[arg(long, value_name = "OBSERVATION")]
        require_coverage: Vec<String>,
        /// Also require evidence for this group, repeatable.
        #[arg(long, requires = "require_coverage")]
        expect_group: Vec<String>,
        /// Exit 3 unless every run read that carries this observation gave the same value, across
        /// every group, and at least one does: the same digest from every install, say. Runs that
        /// failed are left out unless --include-failed. The summary is printed either way.
        #[arg(long, value_name = "OBSERVATION")]
        require_one_value: Option<String>,
        /// Exit 3 unless every group read that has numbers of this observation has a median at
        /// most NUMBER, and at least one group has them: `walk_ms=20`. Can be repeated. NUMBER is in
        /// the observation's unit, or has a unit after it that converts to it: `peak=12GiB`. A
        /// memory size needs the unit (`unit_required`), and a unit that does not convert is refused
        /// (`unit_mismatch`). Flags, text and predictions are refused (`not_numeric`). The summary
        /// is printed either way.
        #[arg(long, value_name = "OBSERVATION=NUMBER[UNIT]", value_parser = parse_bound)]
        require_median_at_most: Vec<(String, summary::Bound)>,
    },
    /// A table of one observation, one row per group, against a baseline.
    ///
    /// Text rows show counts and missing values. Against --baseline, complete groups
    /// compare exact counts for all values. Numeric rows have the count, median, range and unit, and against --baseline, the
    /// difference in percent and whether it is within the noise (as `compare` says). A group of eight numbers or more whose
    /// earlier and later halves differ beyond the noise is flagged as drifted, with how far its median moved.
    /// With --markdown, a Markdown table for a document.
    Report {
        /// The observation to report.
        #[arg(long)]
        observation: String,
        /// The group the others are compared with.
        #[arg(long)]
        baseline: Option<String>,
        /// Print the table as Markdown, ready for a document.
        #[arg(long)]
        markdown: bool,
        #[command(flatten)]
        filter: MeasurementFilter,
        /// Read every run, including those that failed (`completed` false).
        #[arg(long)]
        include_failed: bool,
    },
    /// Put a tag on runs, or take it off with --remove.
    ///
    /// A tag leaves a run as it is; --without-tag leaves tagged runs out of list, summary, compare
    /// and report.
    Tag {
        /// The tag: a name of letters, digits, `_`, `-` and `.`.
        #[arg(long)]
        tag: String,
        /// Take the tag off instead.
        #[arg(long)]
        remove: bool,
        #[command(flatten)]
        scope: mutation::Scope,
    },
    /// Remove runs, by id or by batch.
    ///
    /// On a terminal the user types the number of runs to confirm; --yes skips that. Without a
    /// terminal and without --yes nothing is removed (exit 2).
    Rm {
        #[command(flatten)]
        scope: mutation::Scope,
        /// Remove without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Follow the jobs `spec run --background` started.
    ///
    /// For each, or for the one named: running or finished, its exit code, its last line of
    /// progress, its batch and how many of the batch's runs in the store completed. Without a job,
    /// the newest first, at most ten.
    Status {
        /// A job's id, as `spec run --background` printed it.
        job: Option<String>,
        /// List every job, not only the ten newest.
        #[arg(long, conflicts_with = "job")]
        all: bool,
    },
    /// Compare two groups of one observation, and say whether the difference is noise.
    ///
    /// Numbers and predictions are compared by their medians and a rank test (Mann-Whitney,
    /// two-sided): the difference is within the noise when p is above 0.05 and the ranges of the two
    /// groups overlap; the ranges alone decide for groups too small for p to reach 0.05, three runs
    /// each. Flags, `completed` included, are compared by their counts: the share of
    /// true in each group and the p-value of Fisher's exact test, two-sided. Text output includes
    /// the 95% Newcombe interval for B minus A in percentage points. The difference is
    /// within the noise when p is above 0.05. The test takes each run as independent; runs of one
    /// case repeated tend to agree, which makes p smaller than the evidence deserves.
    Compare {
        /// The observation to compare.
        #[arg(long)]
        observation: String,
        /// The baseline group.
        #[arg(long)]
        a: String,
        /// The group to compare with the baseline.
        #[arg(long)]
        b: String,
        #[command(flatten)]
        filter: CompareFilter,
        /// Read every run, including those that failed (`completed` false). Without it, failed runs are
        /// left out of every observation but `completed`, and each group says how many (`not_completed`).
        #[arg(long)]
        include_failed: bool,
        /// Exit 3 unless the verdict names this group, one of --a and --b, as better: for numbers
        /// and predictions the better side, when the difference is beyond the noise; for flags the side
        /// with the larger share of true, when p is at most 0.05. The comparison is printed either
        /// way; a verdict within the noise is not met.
        #[arg(long, value_name = "GROUP")]
        require_better: Option<String>,
        /// Exit 3 only when the verdict names the other group, of --a and --b, as better: this
        /// group may be better or within the noise. For a check that a change made nothing worse.
        /// The comparison is printed either way.
        #[arg(long, value_name = "GROUP", conflicts_with = "require_better")]
        require_not_worse: Option<String>,
        /// With --require-not-worse only: the check is still met when the other group is better,
        /// if this group's median is worse by at most PERCENT of the other's median, in the
        /// observation's direction. A number above 0. Not for flags (`no_tolerance`).
        #[arg(long, value_name = "PERCENT", requires = "require_not_worse", value_parser = parse_tolerance)]
        tolerance: Option<f64>,
        /// Pair the runs of the two groups by the value of this condition, and test the differences
        /// of the pairs (signed-rank test), instead of comparing the groups as two samples.
        /// Numbers only; not with --tolerance.
        #[arg(long, value_name = "KEY", conflicts_with = "tolerance")]
        pair_by: Option<String>,
        /// Include per-group exclusions and the difference unit in paired JSON.
        #[arg(long, requires = "pair_by")]
        pair_coverage: bool,
    },
}

/// The actions on measurements.
#[derive(Subcommand)]
enum MeasurementAction {
    /// One entry per measurement: its runs, when they were recorded, its groups, its batches and
    /// its observations, with kind and unit.
    ///
    /// The names it shows are the ones summary, compare and report take.
    List {
        /// Omit individual batch rows and keep the count and last ID.
        #[arg(long)]
        compact: bool,
        #[command(flatten)]
        filter: ListFilter,
    },
}

/// The filters of `list` and `measurement list`: any measurement, or one.
#[derive(Args, Clone)]
struct ListFilter {
    /// Only runs of this measurement.
    #[arg(long)]
    measurement: Option<String>,
    /// Only runs in this group.
    #[arg(long)]
    group: Option<String>,
    #[command(flatten)]
    narrow: CommonNarrowArgs,
}

/// The filters of `report`: one required measurement and optional single group.
#[derive(Args, Clone)]
struct MeasurementFilter {
    /// Include resolved filters and per-group evidence counts in the result.
    #[arg(long)]
    selection: bool,
    /// The measurement whose runs are read.
    #[arg(long)]
    measurement: String,
    /// Only runs in this group.
    #[arg(long)]
    group: Option<String>,
    #[command(flatten)]
    narrow: CommonNarrowArgs,
}

/// The filters of `summary`: one required measurement and repeatable `--group`.
#[derive(Args, Clone)]
struct SummaryFilter {
    /// Include resolved filters and per-group evidence counts in the result.
    #[arg(long)]
    selection: bool,
    /// The measurement whose runs are read.
    #[arg(long)]
    measurement: String,
    /// Only runs in this group. Can be repeated.
    #[arg(long = "group", value_name = "GROUP")]
    groups: Vec<String>,
    #[command(flatten)]
    narrow: CommonNarrowArgs,
}

/// The filters of `compare`: one required measurement, no `--group` (compare takes `--a` and `--b`).
#[derive(Args, Clone)]
struct CompareFilter {
    /// Include resolved filters and per-group evidence counts in the result.
    #[arg(long)]
    selection: bool,
    /// The measurement whose runs are read.
    #[arg(long)]
    measurement: String,
    #[command(flatten)]
    narrow: CommonNarrowArgs,
}

/// The filters every reading command shares beside measurement and group.
#[derive(Args, Clone, Default)]
struct CommonNarrowArgs {
    /// Only runs with this condition, as KEY=VALUE. Can be repeated.
    #[arg(long = "condition", value_name = "KEY=VALUE")]
    conditions: Vec<String>,
    /// Only runs of one batch (one `spec run`): its id, or `last` for the batch of the measurement's
    /// newest run.
    #[arg(long)]
    batch: Option<String>,
    /// Leave out runs that carry this tag. Can be repeated.
    #[arg(long = "without-tag", value_name = "TAG")]
    without_tags: Vec<String>,
}

/// The filter a command asked for, whatever flags it came from.
#[derive(Clone, Default)]
struct FilterArgs {
    measurement: Option<String>,
    groups: Vec<String>,
    narrow: CommonNarrowArgs,
}

impl From<ListFilter> for FilterArgs {
    fn from(filter: ListFilter) -> Self {
        Self {
            measurement: filter.measurement,
            groups: filter.group.into_iter().collect(),
            narrow: filter.narrow,
        }
    }
}

impl From<MeasurementFilter> for FilterArgs {
    fn from(filter: MeasurementFilter) -> Self {
        Self {
            measurement: Some(filter.measurement),
            groups: filter.group.into_iter().collect(),
            narrow: filter.narrow,
        }
    }
}

impl From<SummaryFilter> for FilterArgs {
    fn from(filter: SummaryFilter) -> Self {
        Self {
            measurement: Some(filter.measurement),
            groups: filter.groups,
            narrow: filter.narrow,
        }
    }
}

impl From<CompareFilter> for FilterArgs {
    fn from(filter: CompareFilter) -> Self {
        Self {
            measurement: Some(filter.measurement),
            groups: Vec::new(),
            narrow: filter.narrow,
        }
    }
}

struct ActiveWorker {
    worker: jobs::Worker,
    _hold: Option<FsHold>,
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => return parse_failure(error, wants_json(std::env::args_os())),
    };
    let as_json = cli.json;
    let mut active_worker: Option<ActiveWorker> = None;
    match run(cli, &mut active_worker) {
        Ok(answer) => {
            let code = write_answer_code(&answer);
            let _ = io::stderr().flush();
            if let Some(active) = active_worker {
                if let Err(error) = active.worker.finish(code) {
                    let _ = writeln!(
                        io::stderr(),
                        "ledgerbook: could not publish job completion: {error}"
                    );
                    let _ = io::stderr().flush();
                    if code == 0 {
                        return ExitCode::from(1);
                    }
                }
            }
            ExitCode::from(code)
        }
        Err(error) => {
            // A required verdict or summary that did not hold still has its answer to show (ADR j3at).
            let unmet_answer = match &error {
                CliError::VerdictNotMet(unmet) => Some(&unmet.answer),
                CliError::RequirementNotMet(answer) => Some(answer.as_ref()),
                _ => None,
            };
            if let Some(answer) = unmet_answer {
                let code = write_answer_code(answer);
                if code != 0 {
                    let _ = io::stderr().flush();
                    if let Some(active) = active_worker {
                        let _ = active.worker.finish(code);
                    }
                    return ExitCode::from(code);
                }
            }
            report(&error, as_json);
            let _ = io::stdout().flush();
            let _ = io::stderr().flush();
            let code = error.exit_code();
            if let Some(active) = active_worker {
                if let Err(finish_err) = active.worker.finish(code) {
                    let _ = writeln!(
                        io::stderr(),
                        "ledgerbook: could not publish job completion: {finish_err}"
                    );
                    let _ = io::stderr().flush();
                }
            }
            ExitCode::from(code)
        }
    }
}

/// Writes an `Answer` directly to stdout (streaming JSON without building an intermediate String),
/// returning 0 on success, 141 on broken pipe, or 1 on any other I/O error.
fn write_answer_code(answer: &Answer) -> u8 {
    let mut out = io::stdout().lock();
    write_answer_to(&mut out, answer)
}

fn write_answer_to(out: &mut impl Write, answer: &Answer) -> u8 {
    let result: io::Result<()> = match answer {
        Answer::Text(text) => out.write_all(text.as_bytes()).and_then(|()| out.flush()),
        Answer::Json(value) => serde_json::to_writer_pretty(&mut *out, value)
            .map_err(io::Error::from)
            .and_then(|()| out.write_all(b"\n"))
            .and_then(|()| out.flush()),
    };
    match result {
        Ok(()) => 0,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => EXIT_OUTPUT_CLOSED,
        Err(error) => {
            let _ = writeln!(
                io::stderr(),
                "ledgerbook: could not write the result: {error}"
            );
            1
        }
    }
}

/// Writes text to stdout. A closed output, as when piped into `head`, is exit code 141, not a crash.
fn write_out(text: &str) -> ExitCode {
    let mut out = io::stdout().lock();
    ExitCode::from(write_answer_to(&mut out, &Answer::Text(text.to_owned())))
}

/// One line on standard error: `ledgerbook: <message>`, or a JSON object with the error's code.
fn report(error: &CliError, as_json: bool) {
    let line = if as_json {
        let mut body = serde_json::json!({
            "code": error.code(),
            "message": error.to_string(),
            "recovery": error.recovery(),
        });
        if let CliError::BatchMissing(id, places) = error {
            body["batch"] = serde_json::json!(id);
            body["workspaces"] = serde_json::json!(places
                .iter()
                .map(|(name, folder)| serde_json::json!({"name":name,"folder":folder}))
                .collect::<Vec<_>>());
        }
        if let Some(known) = error.known() {
            body["known"] = serde_json::json!(known);
        }
        serde_json::json!({ "error": body }).to_string()
    } else {
        format!("ledgerbook: {error}")
    };
    let _ = writeln!(io::stderr(), "{line}");
}

/// Whether `--json` appears before `--` on the command line. Read from the arguments, not from
/// clap, so a usage error is reported as JSON even when clap cannot make sense of the rest.
fn wants_json(args: impl Iterator<Item = OsString>) -> bool {
    args.skip(1)
        .take_while(|arg| arg != "--")
        .any(|arg| arg == "--json")
}

/// Help and the version go to standard output with exit code 0. A usage error is reported like any
/// other error: one line, exit code 2.
fn parse_failure(error: clap::Error, as_json: bool) -> ExitCode {
    use clap::error::ErrorKind;
    match error.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => write_out(&error.to_string()),
        ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            report(
                &CliError::Usage("a command is needed; see --help".into()),
                as_json,
            );
            ExitCode::from(2)
        }
        _ => {
            report(&CliError::Usage(usage_message(&error.to_string())), as_json);
            ExitCode::from(2)
        }
    }
}

/// clap's message as one line: every line before its `Usage:` and its hints, joined, so the
/// argument it names is kept (ADR yufv).
fn usage_message(rendered: &str) -> String {
    let lines: Vec<&str> = rendered
        .lines()
        .map(str::trim)
        .take_while(|line| !line.starts_with("Usage:"))
        .filter(|line| !line.is_empty() && !line.starts_with("tip:"))
        .map(|line| line.trim_start_matches("error:").trim())
        .collect();
    if lines.is_empty() {
        return "the command line is not valid; see --help".into();
    }
    let mut message = lines[0].to_string();
    for line in &lines[1..] {
        if !message.ends_with(':') {
            message.push(';');
        }
        message.push(' ');
        message.push_str(line);
    }
    format!("{message}; see --help")
}

fn run(cli: Cli, active_worker: &mut Option<ActiveWorker>) -> Result<Answer, CliError> {
    let Cli {
        db,
        command,
        json: machine_output,
        non_interactive,
        max_scan_rows,
        max_memory,
    } = cli;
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
    // The hold on the store's workspace lasts until the command ends.
    let hold: std::cell::RefCell<Option<FsHold>> = std::cell::RefCell::new(None);
    let read = || -> Result<(InspectStore, PathBuf), CliError> {
        let (file, held) = inspection_file(db.as_deref())?;
        *hold.borrow_mut() = held;
        let store = SqliteStore::inspect(&file)?;
        Ok((store, file))
    };
    let check_missing_batch = |store: &InspectStore, file: &Path, filter: &FilterArgs| {
        if let Some(id) = filter.narrow.batch.as_deref().filter(|id| *id != "last") {
            if !store.contains_batch(id)? {
                let places = if db.is_none() {
                    batch_locations(file, id)
                } else {
                    Vec::new()
                };
                return Err(CliError::BatchMissing(id.into(), places));
            }
        }
        Ok(())
    };
    let open = || -> Result<SqliteStore, CliError> {
        let (file, held) = store_file(db.clone())?;
        *hold.borrow_mut() = held;
        Ok(SqliteStore::open(&file)?)
    };
    match command {
        Command::Spec { action } => {
            spec_command(action, db.as_deref(), machine_output, active_worker)
        }
        Command::Migrate { dry_run, backup } => {
            let (file, held) = inspection_file(db.as_deref())?;
            *hold.borrow_mut() = held;
            if dry_run {
                let preview = SqliteStore::inspect_migration(&file)?;
                Ok(output::migration_preview(&preview, machine_output))
            } else {
                let report = SqliteStore::migrate(&file, backup.as_deref())?;
                Ok(output::migration_report(&report, machine_output))
            }
        }
        Command::Store => {
            let (source, workspace, path) = if let Some(path) = db {
                let resolved = std::path::absolute(&path).map_err(|e| {
                    CliError::io(
                        format!("could not resolve store path {}", path.display()),
                        e,
                    )
                })?;
                ("standalone", None, resolved)
            } else {
                let place = workroom_fs::here()?;
                let room = workroom_fs::workroom(&place);
                let name = room.locate(&place.working_dir)?.name;
                let path = room
                    .show(name.as_str())?
                    .folder
                    .join(ledgerbook_sqlite::PRODUCT)
                    .join(ledgerbook_sqlite::FILE_NAME);
                ("workspace", Some(name.to_string()), path)
            };
            if machine_output {
                Ok(Answer::Json(serde_json::json!({
                    "source": source,
                    "workspace": workspace,
                    "path": path.display().to_string(),
                    "exists": path.is_file()
                })))
            } else {
                Ok(Answer::Text(format!(
                    "{source} {} {}\n",
                    workspace.as_deref().unwrap_or("-"),
                    path.display()
                )))
            }
        }
        Command::Report {
            observation,
            baseline,
            markdown,
            filter,
            include_failed,
        } => {
            let (store, file) = read()?;
            let show_selection = filter.selection;
            let filter = resolve_batch(&store, filter.into())?;
            let query = filter_from(&filter)?;
            let which = which_runs(include_failed);
            let mut report_scan = ledgerbook::workflow::ReportScan::new(&observation, which);
            let mut selection_scan =
                show_selection.then(|| selection::SelectionScan::new(include_failed));
            let stats = store.scan_with_stats(&query, scan_limits, &mut |run| {
                report_scan.add_bounded(run, scan_limits)?;
                if let Some(sel) = &mut selection_scan {
                    sel.add(run);
                }
                Ok(())
            })?;
            if stats.matched == 0 {
                check_missing_batch(&store, &file, &filter)?;
            }
            let rows = report_scan.finish(baseline.as_deref())?;
            if rows.is_empty() {
                explain_empty(&store, &filter, Some(&observation), machine_output)?;
            }
            if let Some(base) = &baseline {
                if !rows.iter().any(|row| row.summary.key == *base) {
                    return Err(no_such_group(base, rows.iter().map(|row| &row.summary)));
                }
            }
            for row in rows
                .iter()
                .filter(|row| !machine_output && row.drifted == Some(true))
            {
                let size = row.drift_percent.map_or(String::new(), |p| {
                    format!(", by {}", output::percent_text(p))
                });
                eprintln!(
                    "ledgerbook: group '{}' drifted{size}: its earlier and later runs differ beyond the noise",
                    row.summary.key
                );
            }
            let mut answer = output::report(
                &observation,
                baseline.as_deref(),
                &rows,
                markdown,
                machine_output,
            );
            if let Some(sel) = &selection_scan {
                sel.attach(
                    &filter,
                    stats,
                    &mut answer,
                    std::slice::from_ref(&observation),
                    &[],
                    &[],
                )?;
                if let Some(base) = rows
                    .iter()
                    .find(|r| Some(&r.summary.key) == baseline.as_ref())
                {
                    for row in rows.iter().filter(|r| r.summary.key != base.summary.key) {
                        if base.summary.texts.is_some()
                            || row.summary.texts.is_some()
                            || !has_figures(&base.summary)
                            || !has_figures(&row.summary)
                        {
                            continue;
                        }
                        let test = if let (Some(comparison), Some(number_a), Some(_)) =
                            (&row.comparison, &base.summary.number, &row.summary.number)
                        {
                            summary::GroupComparison::Spread(summary::SpreadComparison {
                                comparison: comparison.clone(),
                                better: summary::better(comparison, number_a.better),
                                signed_difference: None,
                            })
                        } else {
                            summary::compare_groups(&observation, &base.summary, &row.summary)?
                        };
                        verdict::compare(&mut answer, &base.summary, &row.summary, &test);
                    }
                }
            }
            Ok(answer)
        }
        Command::Tag { tag, remove, scope } => {
            ledgerbook::domain::check_name(&tag)
                .map_err(|_| CliError::Usage(format!("'{tag}' is not a tag name")))?;
            scope.execute(
                db.as_deref(),
                mutation::Action::Tag(tag, remove),
                machine_output,
            )
        }
        Command::Rm { scope, yes } => scope.execute(
            db.as_deref(),
            mutation::Action::Remove {
                yes,
                unattended: non_interactive,
            },
            machine_output,
        ),
        Command::Status { job, all } => {
            let (store, file) = read()?;
            let file = fs::canonicalize(&file).map_err(|e| {
                CliError::io(
                    format!("could not resolve store path {}", file.display()),
                    e,
                )
            })?;
            let dir = jobs::dir(&file);
            let legacy = file.with_file_name("jobs");
            if !machine_output
                && legacy.read_dir().is_ok_and(|mut entries| {
                    entries.any(|entry| {
                        entry.is_ok_and(|e| e.path().extension().is_some_and(|ext| ext == "json"))
                    })
                })
            {
                eprintln!(
                    "ledgerbook: older records in {} have no store identity and are excluded",
                    legacy.display()
                );
            }
            let count = |mut job: jobs::Job| -> Result<jobs::Job, CliError> {
                if let Some(batch) = &job.batch {
                    let (completed, not_completed) = store.batch_counts(batch)?;
                    job.completed = Some(completed);
                    job.not_completed = Some(not_completed);
                }
                Ok(job)
            };
            match job {
                Some(id) => Ok(output::job(&count(jobs::read(&dir, &id)?)?, machine_output)),
                None => {
                    let limit = (!all).then_some(STATUS_JOBS);
                    let list = jobs::list(&dir, limit)?;
                    let listed = list
                        .jobs
                        .into_iter()
                        .map(count)
                        .collect::<Result<Vec<_>, _>>()?;
                    if list.truncated && !machine_output {
                        eprintln!(
                            "ledgerbook: showing the newest {} of {} jobs; use --all to list every job",
                            listed.len(),
                            list.total
                        );
                    }
                    Ok(output::jobs(&listed, list.truncated, machine_output))
                }
            }
        }
        Command::Record { file, conditions } => {
            // Confirm workspace resolution (without creating files) and validate flags, input JSON,
            // and domain rules before creating or opening a store.
            if db.is_none() {
                let place = workroom_fs::here()?;
                let room = workroom_fs::workroom(&place);
                room.locate(&place.working_dir)?;
            }
            let from_flags = parse_conditions(&conditions)?;
            let text = read_input(file)?;
            let mut data = json::run_data_from_json(&text, now_ms()?)?;
            data.conditions = layer_conditions(machine_conditions(), data.conditions, from_flags);
            data.validate()
                .map_err(ledgerbook::error::RecordError::Invalid)?;
            let mut store = open()?;
            Ok(output::recorded(record(&mut store, data)?, machine_output))
        }
        Command::Run {
            conditions,
            command,
        } => {
            // Flags are checked before the command starts, so a bad flag runs nothing.
            let from_flags = parse_conditions(&conditions)?;
            if command.first().is_none_or(|name| name.is_empty()) {
                return Err(CliError::Usage("run needs a program name".into()));
            }
            let mut store = open()?;
            let program = measurement_system(interrupt_flag());
            let mut data = ledgerbook_run::measure(&program, &command, now_ms()?)?;
            data.conditions = layer_conditions(machine_conditions(), data.conditions, from_flags);
            let id = record(&mut store, data).map_err(|error| match error {
                ledgerbook::error::RecordError::Store(e) => CliError::AfterRun(e),
                other => CliError::Record(other),
            })?;
            Ok(output::recorded(id, machine_output))
        }
        Command::Schema => Ok(Answer::Json(schema::document())),
        Command::Measurement {
            action: MeasurementAction::List { filter, compact },
        } => {
            let (store, file) = read()?;
            let filter = resolve_batch(&store, filter.into())?;
            let (all, _) = ledgerbook::overview::describe_with_stats(
                &store,
                &filter_from(&filter)?,
                scan_limits,
            )?;
            if all.is_empty() {
                check_missing_batch(&store, &file, &filter)?;
            }
            Ok(output::measurements(&all, compact, machine_output))
        }
        Command::List { filter, limit, all } => {
            let (store, file) = read()?;
            let filter_args = resolve_batch(&store, filter.into())?;
            let shown = if all {
                None
            } else {
                Some(limit.map_or(DEFAULT_LIST_LIMIT, |n| {
                    usize::try_from(n).unwrap_or(usize::MAX)
                }))
            };
            let mut filter = filter_from(&filter_args)?;
            filter.limit = shown;
            let (runs, stats) = store.list_with_stats(&filter, scan_limits)?;
            if runs.is_empty() && !stats.truncated {
                check_missing_batch(&store, &file, &filter_args)?;
            }
            if stats.truncated {
                let shown = match runs.len() {
                    1 => "the newest run".to_string(),
                    n => format!("the newest {n} runs"),
                };
                if !machine_output {
                    eprintln!(
                        "ledgerbook: showing {shown}; more match (scanned {}). Use --limit N or --all",
                        stats.scanned
                    );
                }
            }
            let tags = if machine_output {
                let ids: Vec<RunId> = runs.iter().map(|run| run.id).collect();
                let mut by_id = store.tags_of_many(&ids)?;
                Some(
                    runs.iter()
                        .map(|run| by_id.remove(&run.id).unwrap_or_default())
                        .collect::<Vec<_>>(),
                )
            } else {
                None
            };
            Ok(output::runs(&runs, tags.as_deref(), stats, machine_output))
        }
        Command::Show { id } => {
            let (store, _) = read()?;
            let run = store.get(RunId(id))?;
            let tags = store.tags_of(run.id)?;
            Ok(output::run(&run, &tags, machine_output))
        }
        Command::Summary {
            observation,
            filter,
            include_failed,
            require_completed,
            require_coverage,
            expect_group,
            require_one_value,
            require_median_at_most,
        } => {
            let (store, file) = read()?;
            let show_selection = filter.selection;
            let mut filter_args: FilterArgs = filter.into();
            // Deduplicate requested groups while preserving deterministic order.
            let group_set: std::collections::BTreeSet<String> =
                filter_args.groups.iter().cloned().collect();
            filter_args.groups = group_set.iter().cloned().collect();
            let filter = resolve_batch(&store, filter_args)?;
            let query = filter_from(&filter)?;
            let multi_group = group_set.len() > 1;
            let needs_selection = show_selection || !require_coverage.is_empty();
            let which = which_runs(include_failed);
            let mut single_scan = observation
                .as_deref()
                .map(|name| summary::SummaryScan::new(name, which));
            let mut all_scan = observation
                .is_none()
                .then(|| summary::AllSummaryScan::new(which));
            let mut completed_scan = require_completed.then(summary::CompletedScan::default);
            let mut one_value_scan = require_one_value
                .as_deref()
                .map(|name| summary::OneValueScan::new(name, which));
            // Only create extra SummaryScans when `--observation` is set and a bound names another observation.
            let mut extra_bound_scans =
                std::collections::BTreeMap::<String, summary::SummaryScan>::new();
            if let Some(primary) = observation.as_deref() {
                for (bound_obs, _) in &require_median_at_most {
                    if bound_obs != primary && !extra_bound_scans.contains_key(bound_obs) {
                        extra_bound_scans.insert(
                            bound_obs.clone(),
                            summary::SummaryScan::new(bound_obs, which),
                        );
                    }
                }
            }
            let mut selection_scan =
                needs_selection.then(|| selection::SelectionScan::new(include_failed));
            let mut multi_group_matched = 0usize;
            let mut stats = store.scan_with_stats(&query, scan_limits, &mut |run| {
                if multi_group && !group_set.contains(run.group_key().as_ref()) {
                    return Ok(());
                }
                multi_group_matched += 1;
                if let Some(scan) = &mut single_scan {
                    scan.add_bounded(run, scan_limits)?;
                }
                if let Some(scan) = &mut all_scan {
                    scan.add_bounded(run, scan_limits)?;
                }
                if let Some(scan) = &mut completed_scan {
                    scan.add(run);
                }
                if let Some(scan) = &mut one_value_scan {
                    scan.add(run);
                }
                for scan in extra_bound_scans.values_mut() {
                    scan.add_bounded(run, scan_limits)?;
                }
                if let Some(sel) = &mut selection_scan {
                    sel.add(run);
                }
                Ok(())
            })?;
            if multi_group {
                stats.matched = multi_group_matched;
            }
            if stats.matched == 0 {
                check_missing_batch(&store, &file, &filter)?;
            }
            let summaries = match (observation.as_ref(), single_scan, all_scan) {
                (Some(name), Some(scan), _) => vec![(name.clone(), scan.finish()?)],
                (None, _, Some(scan)) => scan.finish()?,
                _ => Vec::new(),
            };
            let measurement = filter.measurement.as_deref().unwrap_or_default();
            if let Some(name) = require_one_value.as_deref() {
                ledgerbook::overview::check_names(&store, measurement, Some(name))?;
            }
            let mut checked_bound_names = std::collections::BTreeSet::new();
            for (name, _) in &require_median_at_most {
                if checked_bound_names.insert(name.as_str()) {
                    ledgerbook::overview::check_names(&store, measurement, Some(name))?;
                }
            }
            let mut finished_extra = std::collections::BTreeMap::<String, Vec<GroupSummary>>::new();
            for (name, scan) in extra_bound_scans {
                finished_extra.insert(name, scan.finish()?);
            }
            let mut median_checks = Vec::with_capacity(require_median_at_most.len());
            for (name, bound) in &require_median_at_most {
                let groups: &[GroupSummary] =
                    if let Some(found) = summaries.iter().find(|(obs, _)| obs == name) {
                        &found.1
                    } else if let Some(found) = finished_extra.get(name) {
                        found.as_slice()
                    } else {
                        &[]
                    };
                median_checks.push(summary::check_median_at_most(groups, name, bound)?);
            }
            let passed = completed_scan.map(summary::CompletedScan::finish);
            let one_value = one_value_scan.map(summary::OneValueScan::finish);
            if require_coverage.is_empty() && summaries.iter().all(|(_, groups)| groups.is_empty())
            {
                explain_empty(&store, &filter, observation.as_deref(), machine_output)?;
            }
            let mut answer = output::summary(
                filter.measurement.as_deref().unwrap_or_default(),
                &summaries,
                machine_output,
            );
            output::summary_required(
                &mut answer,
                passed.as_ref(),
                one_value.as_ref(),
                &median_checks,
            );
            let covered = if let Some(sel) = &selection_scan {
                let names: Vec<_> = summaries.iter().map(|(name, _)| name.clone()).collect();
                sel.attach(
                    &filter,
                    stats,
                    &mut answer,
                    &names,
                    &expect_group,
                    &require_coverage,
                )?
            } else {
                true
            };
            let met = covered
                && passed.as_ref().is_none_or(|c| c.met)
                && one_value.as_ref().is_none_or(|c| c.met)
                && median_checks.iter().all(|c| c.met);
            if met {
                Ok(answer)
            } else {
                Err(CliError::RequirementNotMet(Box::new(answer)))
            }
        }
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
        } => {
            if a == b {
                return Err(CliError::Usage("compare needs distinct --a and --b".into()));
            }
            let (rule, wanted) = match (require_better, require_not_worse) {
                (Some(group), _) => (output::Rule::Better, Some(group)),
                (None, group) => (output::Rule::NotWorse, group),
            };
            if let Some(group) = &wanted {
                if group != &a && group != &b {
                    return Err(CliError::Usage(format!(
                        "--{} names '{group}', which is neither --a '{a}' nor --b '{b}'",
                        rule.flag()
                    )));
                }
            }
            let (store, file) = read()?;
            let show_selection = filter.selection;
            let filter = resolve_batch(&store, filter.into())?;
            let (runs, stats) = store.list_with_stats(&filter_from(&filter)?, scan_limits)?;
            if runs.is_empty() {
                check_missing_batch(&store, &file, &filter)?;
            }
            let selection =
                show_selection.then(|| selection::SelectionScan::from_runs(&runs, include_failed));
            if let Some(key) = pair_by {
                return compare_paired(
                    &store,
                    &filter,
                    &runs,
                    &observation,
                    &a,
                    &b,
                    &key,
                    include_failed,
                    pair_coverage,
                    selection.as_ref().map(|sel| (sel, &filter, stats)),
                    rule,
                    wanted,
                    machine_output,
                );
            }
            summary::check_comparable(&runs, &observation)?;
            let groups = summary::summarise(&runs, &observation, which_runs(include_failed))?;
            if groups.is_empty() {
                explain_empty(&store, &filter, Some(&observation), machine_output)?;
            }
            let group_a = find_group(&groups, &a)?;
            let group_b = find_group(&groups, &b)?;
            let compared = summary::compare_groups(&observation, group_a, group_b)
                .map_err(|error| not_comparable(error, group_a, group_b))?;
            let mut answer =
                output::comparison(&observation, group_a, group_b, &compared, machine_output);
            if let Some(sel) = &selection {
                sel.attach(
                    &filter,
                    stats,
                    &mut answer,
                    std::slice::from_ref(&observation),
                    &[a.clone(), b.clone()],
                    &[],
                )?;
                verdict::compare(&mut answer, group_a, group_b, &compared);
            }
            let Some(group) = wanted else {
                return Ok(answer);
            };
            let side = if group == a { Side::A } else { Side::B };
            let met = match (rule, tolerance) {
                (output::Rule::Better, _) => compared.favoured() == Some(side),
                (output::Rule::NotWorse, None) => compared.not_worse(side),
                (output::Rule::NotWorse, Some(percent)) => summary::not_worse_within(
                    &observation,
                    group_a,
                    group_b,
                    &compared,
                    side,
                    percent,
                )?,
            };
            let selection_winner = selection.as_ref().map(|_| {
                compared.favoured().map(|s| match s {
                    Side::A => a.as_str(),
                    Side::B => b.as_str(),
                })
            });
            output::required(&mut answer, rule, &group, met, tolerance, selection_winner);
            if met {
                Ok(answer)
            } else {
                Err(CliError::VerdictNotMet(Box::new(error::Unmet {
                    group,
                    answer,
                })))
            }
        }
    }
}

/// Inspection does not initialize a missing product directory or database.
fn inspection_file(asked_for: Option<&Path>) -> Result<(PathBuf, Option<FsHold>), CliError> {
    if let Some(path) = asked_for {
        return Ok((path.to_owned(), None));
    }
    let place = workroom_fs::here()?;
    let room = workroom_fs::workroom(&place);
    match ledgerbook_sqlite::locate_existing_store(&room, &place.working_dir)? {
        Ok(found) => Ok((found.file, Some(found.hold))),
        Err(file) => Err(ledgerbook::error::StoreError::Unreachable(format!(
            "no readable store at {}",
            file.display()
        ))
        .into()),
    }
}

fn batch_locations(local: &Path, id: &str) -> Vec<(String, String)> {
    let Ok(place) = workroom_fs::here() else {
        return vec![];
    };
    let Ok(entries) = workroom_fs::workroom(&place).list() else {
        return vec![];
    };
    entries
        .into_iter()
        .filter_map(|entry| {
            let file = entry
                .folder
                .join(ledgerbook_sqlite::PRODUCT)
                .join(ledgerbook_sqlite::FILE_NAME);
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

fn store_file(asked_for: Option<PathBuf>) -> Result<(PathBuf, Option<FsHold>), CliError> {
    let (path, hold) = match asked_for {
        Some(path) => (path, None),
        None => {
            let place = workroom_fs::here()?;
            let room = workroom_fs::workroom(&place);
            let found = ledgerbook_sqlite::locate_store(&room, &place.working_dir)?;
            (found.file, Some(found.hold))
        }
    };
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(CliError::DataDir)?;
    }
    Ok((path, hold))
}

/// `compare --pair-by KEY` (ADR 3e7w): the runs of `a` and `b` paired by the value of `key`, and
/// the differences of the pairs tested.
#[allow(clippy::too_many_arguments)]
fn compare_paired(
    store: &impl ReadStore,
    filter: &FilterArgs,
    runs: &[Run],
    observation: &str,
    a: &str,
    b: &str,
    key: &str,
    include_failed: bool,
    coverage: bool,
    selection: Option<(&selection::SelectionScan, &FilterArgs, ScanStats)>,
    rule: output::Rule,
    wanted: Option<String>,
    as_json: bool,
) -> Result<Answer, CliError> {
    let measurement = filter.measurement.as_deref().unwrap_or_default();
    ledgerbook::overview::check_names(store, measurement, Some(observation))?;
    let analysis = ledgerbook::pairing::analyse(runs, observation, a, b, key, include_failed)?;
    let paired = &analysis.test;
    let mut answer = output::paired(observation, key, a, b, &analysis, coverage, as_json);
    if let Some((selected, filter, stats)) = selection {
        selected.attach(
            filter,
            stats,
            &mut answer,
            &[observation.to_string()],
            &[a.into(), b.into()],
            &[],
        )?;
        verdict::paired(&mut answer, a, b, &analysis);
    }
    let Some(group) = wanted else {
        return Ok(answer);
    };
    let side = if group == a { Side::A } else { Side::B };
    let met = match rule {
        output::Rule::Better => paired.better == Some(side),
        output::Rule::NotWorse => {
            let other = if side == Side::A { Side::B } else { Side::A };
            paired.better != Some(other)
        }
    };
    let selection_winner = selection.as_ref().map(|_| {
        paired.better.map(|s| match s {
            Side::A => a,
            Side::B => b,
        })
    });
    output::required(&mut answer, rule, &group, met, None, selection_winner);
    if met {
        Ok(answer)
    } else {
        Err(CliError::VerdictNotMet(Box::new(error::Unmet {
            group,
            answer,
        })))
    }
}

fn which_runs(include_failed: bool) -> Runs {
    if include_failed {
        Runs::All
    } else {
        Runs::Completed
    }
}

fn find_group<'a>(groups: &'a [GroupSummary], key: &str) -> Result<&'a GroupSummary, CliError> {
    groups
        .iter()
        .find(|group| group.key == key)
        .ok_or_else(|| no_such_group(key, groups.iter()))
}

/// A group that is not there, with the groups that are.
fn no_such_group<'a>(key: &str, groups: impl Iterator<Item = &'a GroupSummary>) -> CliError {
    CliError::NoSuchGroup(key.to_string(), groups.map(|g| g.key.clone()).collect())
}

/// Why an answer is empty: a name the store does not hold is an error, with the names it does
/// (the core's check); otherwise the filters left no run, which standard error says (ADR yufv).
fn explain_empty(
    store: &impl ReadStore,
    filter: &FilterArgs,
    observation: Option<&str>,
    machine_output: bool,
) -> Result<(), CliError> {
    let measurement = filter.measurement.as_deref().unwrap_or_default();
    ledgerbook::overview::check_names(store, measurement, observation)?;
    if machine_output {
        return Ok(());
    }
    let what = match observation {
        Some(name) => format!("a number, flag, text or prediction of '{name}'"),
        None => "a number, flag, text or prediction".to_string(),
    };
    eprintln!("ledgerbook: no run of '{measurement}' that matches the filters has {what}");
    Ok(())
}

/// The library's refusal of a group with no figures, with the group's name and the count of runs
/// left out, so the command can say what to do: pass `--include-failed`.
fn not_comparable(error: SummaryError, a: &GroupSummary, b: &GroupSummary) -> CliError {
    let side = if has_figures(a) { b } else { a };
    match error {
        SummaryError::NoFigures(_) => CliError::NoFigures(side.key.clone(), side.not_completed),
        other => CliError::Summary(other),
    }
}

/// Whether a group has any figures of its observation.
fn has_figures(group: &GroupSummary) -> bool {
    group.number.is_some()
        || group.predicted.is_some()
        || group.flags.is_some()
        || group.texts.is_some()
}

fn filter_from(args: &FilterArgs) -> Result<Filter, CliError> {
    let narrow = &args.narrow;
    let mut conditions = parse_conditions(&narrow.conditions)?;
    if let Some(batch) = &narrow.batch {
        if conditions
            .insert(ledgerbook::workflow::BATCH.to_string(), batch.clone())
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
fn resolve_batch(store: &impl ReadStore, mut args: FilterArgs) -> Result<FilterArgs, CliError> {
    filter_from(&args)?;
    if args.narrow.batch.as_deref() == Some("last") {
        let mut without = args.clone();
        without.narrow.batch = None;
        let query = filter_from(&without)?;
        let latest = if args.groups.len() > 1 {
            let group_set: std::collections::BTreeSet<&str> =
                args.groups.iter().map(String::as_str).collect();
            let mut newest: Option<((i64, RunId), String)> = None;
            store.scan(&query, &mut |run| {
                if !group_set.contains(run.group_key().as_ref()) {
                    return;
                }
                if let Some(batch) = run.data.conditions.get(ledgerbook::workflow::BATCH) {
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
fn confirmed(count: usize) -> Result<bool, CliError> {
    if !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
        return Ok(false);
    }
    eprint!("ledgerbook: type {count} to remove {count} runs: ");
    let mut answer = String::new();
    io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|e| CliError::io("could not read confirmation from standard input", e))?;
    Ok(answer.trim() == count.to_string())
}

/// How many runs `list` shows unless told otherwise. Listing every run of a large store holds all of
/// them in memory: 934 MiB at 100,000 runs (ADR j3at).
const DEFAULT_LIST_LIMIT: usize = 1000;

/// The actions on specs.
#[derive(Subcommand)]
enum SpecAction {
    /// Check a spec and list its cells, with their commands; runs nothing.
    ///
    /// Each cell is shown with its command, service, copies and predictors. The spec format is in
    /// `ledgerbook schema`, under input.spec.
    Check {
        /// The spec file (TOML).
        file: PathBuf,
        /// Only the cell named NAME, its group, with its whole grid of repeats. Repeatable. A name
        /// no cell has is refused, and the error lists the names there are.
        #[arg(long = "cell", value_name = "NAME")]
        cell: Vec<String>,
    },
    /// Run every cell of a spec and record every run, as one batch.
    ///
    /// - Each cell runs its warm-up runs, then its recorded runs, cell by cell or as the spec's
    ///   `order` says. A run is stored as it ends; one that does not pass is recorded too.
    /// - `setup` runs once first, `prepare` and `cleanup` around every run; none of them is timed.
    /// - A `[service]` is started before the command and stopped after it; each `[[prediction]]`
    ///   runs its predictor before the run.
    /// - With `copies = N`, each run starts N copies of the command at once and records one run.
    /// - With `[[observe]]` entries, the command prints any JSON, and each entry names a value in it;
    ///   without them, the command prints a run (`ledgerbook schema`, under input.run).
    /// - The batch's id is printed; `--batch ID` or `--batch last` reads its runs back.
    /// - Progress goes to standard error. Ctrl-C stops what is running and exits 130.
    ///
    /// The spec format is in `ledgerbook schema`, under input.spec.
    Run {
        /// The spec file (TOML).
        file: PathBuf,
        /// Start the run as a process of its own and return; `ledgerbook status` follows it.
        #[arg(long)]
        background: bool,
        /// Internal handoff for a previously published launch record.
        #[arg(long, hide = true, conflicts_with = "background")]
        worker_id: Option<String>,
        /// Only the cell named NAME, its group, with its whole grid of repeats. Repeatable, so
        /// `--cell A --cell B` runs both. A name no cell has is refused before anything runs.
        #[arg(long = "cell", value_name = "NAME")]
        cell: Vec<String>,
    },
}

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

fn spec_command(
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
            Ok(output::spec_checked(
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
            Ok(output::job_started(&job, machine_output))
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
            let mut progress = std::collections::VecDeque::new();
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
            let mut result = output::spec_run(&recorded, &batch, machine_output);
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

/// The measurement keeps each launching thread alive while it owns a child.
/// The detached job worker itself must survive the CLI that submitted it.
fn measurement_system(interrupted: Arc<AtomicBool>) -> System {
    let system = System::new(interrupted);
    #[cfg(target_os = "linux")]
    let system = system.kill_on_parent_exit();
    system
}

/// How long the runner waits between two requests to a service's `ready` URL.
const READY_POLL: Duration = Duration::from_millis(100);

/// A flag that is set when the user interrupts with Ctrl-C (or the process is asked to end). The
/// commands that start programs watch it, stop what they started, and exit 130 (ADR 23x5).
fn interrupt_flag() -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    let set = flag.clone();
    if let Err(error) = ctrlc::set_handler(move || set.store(true, Ordering::SeqCst)) {
        eprintln!(
            "ledgerbook: warning: Ctrl-C cannot be handled ({error}); an interrupt may leave a started program running"
        );
    }
    flag
}

/// `OBSERVATION=NUMBER[UNIT]` for `--require-median-at-most` (ADR 2etn): a name, a finite number
/// parsed from its leading numeric prefix, and an optional unit suffix (such as `GiB`, `tok/s`,
/// `passes/hour`, or `%`).
fn parse_bound(text: &str) -> Result<(String, summary::Bound), String> {
    let (name, rest) = text
        .split_once('=')
        .ok_or_else(|| format!("'{text}' is not OBSERVATION=NUMBER[UNIT]"))?;
    if name.is_empty() {
        return Err(format!("'{text}' names no observation"));
    }
    let bytes = rest.as_bytes();
    let mut idx = 0;
    if bytes.get(idx).is_some_and(|b| *b == b'+' || *b == b'-') {
        idx += 1;
    }
    let int_start = idx;
    while bytes.get(idx).is_some_and(u8::is_ascii_digit) {
        idx += 1;
    }
    let mut has_digits = idx > int_start;
    if bytes.get(idx) == Some(&b'.') {
        idx += 1;
        let frac_start = idx;
        while bytes.get(idx).is_some_and(u8::is_ascii_digit) {
            idx += 1;
        }
        if idx > frac_start {
            has_digits = true;
        }
    }
    if !has_digits {
        return Err(format!("'{rest}' is not a number"));
    }
    if bytes.get(idx).is_some_and(|b| *b == b'e' || *b == b'E') {
        let mut exp = idx + 1;
        let has_sign = bytes.get(exp).is_some_and(|b| *b == b'+' || *b == b'-');
        if has_sign {
            exp += 1;
        }
        let exp_digits_start = exp;
        while bytes.get(exp).is_some_and(u8::is_ascii_digit) {
            exp += 1;
        }
        if exp > exp_digits_start {
            idx = exp;
        } else if has_sign || exp == bytes.len() {
            return Err(format!("'{rest}' has an incomplete exponent"));
        }
    }
    let (number, unit) = rest.split_at(idx);
    let value: f64 = number
        .parse()
        .map_err(|_| format!("'{number}' is not a number"))?;
    if !value.is_finite() {
        return Err(format!("'{number}' is not a finite number"));
    }
    if !unit.is_empty() && unit.chars().any(char::is_whitespace) {
        return Err(format!(
            "unit '{unit}' in '{text}' may not contain whitespace"
        ));
    }
    let unit = (!unit.is_empty()).then(|| unit.to_string());
    Ok((name.to_string(), summary::Bound { value, unit }))
}

/// A percent above 0 for `--tolerance` (ADR 2etn).
fn parse_tolerance(text: &str) -> Result<f64, String> {
    match text.parse::<f64>() {
        Ok(percent) if percent.is_finite() && percent > 0.0 => Ok(percent),
        _ => Err(format!("'{text}' is not a percent above 0")),
    }
}

/// Memory size limit in bytes (e.g. `0`, `65536`, `64KiB`, `256MiB`, `1GiB`).
fn parse_memory_limit(text: &str) -> Result<usize, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("memory limit cannot be empty".into());
    }
    let (digits, unit) = trimmed.split_at(
        trimmed
            .trim_end_matches(|c: char| c.is_ascii_alphabetic())
            .len(),
    );
    let value: usize = digits
        .parse()
        .map_err(|_| format!("'{text}' is not a memory size (e.g. 64KiB, 256MiB, or 0)"))?;
    let multiplier: usize = match unit {
        "" | "B" | "b" => 1,
        "K" | "KB" | "kB" => 1_000,
        "KiB" | "kib" => 1_024,
        "M" | "MB" => 1_000_000,
        "MiB" | "mib" => 1_024 * 1_024,
        "G" | "GB" => 1_000_000_000,
        "GiB" | "gib" => 1_024 * 1_024 * 1_024,
        _ => {
            return Err(format!(
                "unknown memory unit '{unit}' in '{text}'; use B, KiB, MiB, or GiB"
            ))
        }
    };
    value
        .checked_mul(multiplier)
        .ok_or_else(|| format!("memory limit '{text}' overflows"))
}

fn parse_conditions(items: &[String]) -> Result<Conditions, CliError> {
    let mut result = Conditions::new();
    for item in items {
        let Some((key, value)) = item.split_once('=').filter(|(k, _)| !k.is_empty()) else {
            return Err(CliError::Usage(format!(
                "condition '{item}' must be KEY=VALUE"
            )));
        };
        if result.insert(key.into(), value.into()).is_some() {
            return Err(CliError::Usage(format!("duplicate condition '{key}'")));
        }
    }
    Ok(result)
}

fn read_input(file: Option<PathBuf>) -> Result<String, CliError> {
    match file {
        Some(path) => fs::read_to_string(&path)
            .map_err(|e| CliError::io(format!("could not read input file {}", path.display()), e)),
        None => {
            let mut text = String::new();
            io::stdin()
                .read_to_string(&mut text)
                .map_err(|e| CliError::io("could not read standard input", e))?;
            Ok(text)
        }
    }
}

pub(crate) fn now_ms() -> Result<i64, CliError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| CliError::Clock)?;
    i64::try_from(elapsed.as_millis()).map_err(|_| CliError::Clock)
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    /// Every command the start-here text shows parses: its command names and its flags exist.
    #[test]
    fn the_start_here_text_shows_real_commands() {
        let commands: Vec<&str> = START_HERE
            .lines()
            .filter(|line| line.trim_start().starts_with("ledgerbook "))
            // A command ends where its explanation begins: after two spaces.
            .map(|line| line.trim_start().split("  ").next().unwrap())
            .collect();
        assert!(commands.len() >= 4, "{commands:?}");
        for command in commands {
            let parsed = Cli::command().try_get_matches_from(command.split_whitespace());
            assert!(parsed.is_ok(), "'{command}' does not parse: {parsed:?}");
        }
    }

    #[test]
    fn the_root_help_ends_with_the_start_here_text() {
        let help = Cli::command().render_long_help().to_string();
        assert!(help.contains("Start here:"), "{help}");
        assert!(
            help.trim_end().ends_with("every spec run records."),
            "{help}"
        );
    }

    /// Principle 0005: every command and flag has help text.
    #[test]
    fn every_command_and_argument_has_help_text() {
        fn check(command: &clap::Command, path: &str) {
            assert!(
                command.get_about().is_some(),
                "command '{path}' has no help text"
            );
            for arg in command.get_arguments() {
                let id = arg.get_id().as_str();
                if id == "help" || id == "version" {
                    continue;
                }
                assert!(arg.get_help().is_some(), "'{path} {id}' has no help text");
            }
            for sub in command.get_subcommands() {
                check(sub, &format!("{path} {}", sub.get_name()));
            }
        }
        check(&Cli::command(), "ledgerbook");
    }

    #[test]
    fn the_command_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parse_bound_handles_real_units_and_rejects_malformed_prefixes() {
        let cases = [
            ("rate=10passes/hour", "rate", 10.0, Some("passes/hour")),
            ("speed=42.5tok/s", "speed", 42.5, Some("tok/s")),
            ("util=99.5%", "util", 99.5, Some("%")),
            ("peak=1e3MiB", "peak", 1000.0, Some("MiB")),
            ("lat=1.5e-2ms", "lat", 0.015, Some("ms")),
            ("count=20", "count", 20.0, None),
            ("delta=-3.5ms", "delta", -3.5, Some("ms")),
            ("errs=5events", "errs", 5.0, Some("events")),
        ];
        for (input, exp_name, exp_val, exp_unit) in cases {
            let (name, bound) = parse_bound(input).unwrap_or_else(|e| panic!("{input}: {e}"));
            assert_eq!(name, exp_name);
            assert!((bound.value - exp_val).abs() < 1e-12, "{input}");
            assert_eq!(bound.unit.as_deref(), exp_unit, "{input}");
        }
        for bad in [
            "x=1e", "x=1E", "x=1e+", "x=1e-", "x=1e+ms", "x=inf", "x=NaN", "x=abc", "=3", "x",
            "x=10 ms",
        ] {
            assert!(parse_bound(bad).is_err(), "expected error for {bad}");
        }
    }

    #[test]
    fn write_answer_returns_141_on_broken_pipe_and_1_on_other_io_errors() {
        struct FailingWriter(io::ErrorKind);
        impl Write for FailingWriter {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::from(self.0))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let text = Answer::Text("hello\n".into());
        let json = Answer::Json(serde_json::json!({"ok": true}));
        assert_eq!(
            write_answer_to(&mut FailingWriter(io::ErrorKind::BrokenPipe), &text),
            EXIT_OUTPUT_CLOSED
        );
        assert_eq!(
            write_answer_to(&mut FailingWriter(io::ErrorKind::BrokenPipe), &json),
            EXIT_OUTPUT_CLOSED
        );
        assert_eq!(
            write_answer_to(&mut FailingWriter(io::ErrorKind::PermissionDenied), &text),
            1
        );
        assert_eq!(
            write_answer_to(&mut FailingWriter(io::ErrorKind::PermissionDenied), &json),
            1
        );
    }
}
