//! The `poet-eval` command: records runs, lists and shows them, and summarises and compares groups.
//! It follows the command-line rules of principle 0005: results on standard output, everything else
//! on standard error, and `--json` for scripts.

mod cmd;
mod error;
mod jobs;
mod mutation;
mod render;
mod schema;
mod selection;
mod verdict;

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Args, Parser, Subcommand};
use poet_eval::domain::Conditions;
use poet_eval::summary;
use poet_workspace_fs::FsHold;

use error::CliError;

/// Default maximum candidate rows a read command may scan before refusing (0 disables).
pub(crate) const DEFAULT_MAX_SCAN_ROWS: usize = 5_000_000;
/// Default maximum approximate heap memory a read command may retain (256 MiB; 0 disables).
pub(crate) const DEFAULT_MAX_MEMORY_BYTES: usize = 256 * 1024 * 1024;

/// The root help ends with this: what the product is for, and how to start. A test checks that each
/// command in it is a real command, so it cannot go stale unseen.
const START_HERE: &str =
    "Start here: compare two shell commands in one line, or write a TOML spec with a command,
a grid of parameters and the runs per cell. Every spec run is kept, with its conditions.

  poet-eval quick --runs 5 CMD_A CMD_B           zero-config A/B wall-time comparison
  poet-workspace init --name NAME                one workspace for each project
  poet-eval spec check bench.toml                list the cells; runs nothing
  poet-eval spec run bench.toml                  run every cell and record every run
  poet-eval measurement list                     what the store holds: names to read back
  poet-eval summary --measurement M              the spread of every observation, by group
  poet-eval compare --measurement M --observation OBSERVATION --a GROUP --b GROUP
  poet-eval report --measurement M --observation OBSERVATION --batch last --markdown

`poet-eval schema` prints the formats (a spec, a run, every --json output, the error
codes) and the observations that every spec run records.";

#[derive(Parser)]
#[command(
    name = "poet-eval",
    version,
    about = "Record, keep and compare measurements",
    after_help = START_HERE
)]
pub(crate) struct Cli {
    /// The store file. By default: ~/.chrysopoet/workspaces/<workspace>/poet-eval/poet-eval.db, for
    /// the workspace this directory belongs to. Create a workspace with `poet-workspace init`.
    #[arg(long, global = true, env = "POET_EVAL_DB")]
    pub(crate) db: Option<PathBuf>,
    /// Print the result, or the error, as JSON.
    #[arg(long, global = true)]
    pub(crate) json: bool,
    /// Refuse any operation requiring terminal confirmation unless --yes was supplied.
    #[arg(long, global = true)]
    pub(crate) non_interactive: bool,
    /// Maximum candidate rows a read command may scan before refusing (0 for unlimited).
    #[arg(
        long,
        global = true,
        env = "POET_EVAL_MAX_SCAN_ROWS",
        value_name = "ROWS"
    )]
    pub(crate) max_scan_rows: Option<usize>,
    /// Maximum approximate memory a read command may retain, such as 256MiB or 64KiB (0 for unlimited).
    #[arg(long, global = true, env = "POET_EVAL_MAX_MEMORY", value_name = "SIZE", value_parser = parse_memory_limit)]
    pub(crate) max_memory: Option<usize>,
    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Zero-config A/B comparison of two shell commands by wall-clock time.
    ///
    /// Runs both commands interleaved, compares wall-clock duration with the exact Mann-Whitney
    /// rank test, and prints a verdict without needing a spec, workspace, or database.
    Quick {
        /// Number of timed runs per command.
        #[arg(long, default_value_t = 5, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
        runs: u64,
        /// Number of untimed warmup runs per command before measuring.
        #[arg(long, default_value_t = 0, value_name = "N")]
        warmup: u64,
        /// Baseline shell command (group A).
        cmd_a: String,
        /// Candidate shell command (group B).
        cmd_b: String,
    },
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
    /// The format is in `poet-eval schema`, under input.run.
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
    /// reads (`poet-eval schema`, under input.run); its standard error is shown. Nothing is
    /// recorded if it fails. The program is recorded, not its arguments.
    Run {
        /// A condition as KEY=VALUE. It overrides the run's own conditions.
        #[arg(long = "condition", value_name = "KEY=VALUE")]
        conditions: Vec<String>,
        /// The program and its arguments.
        #[arg(last = true, required = true, value_name = "COMMAND")]
        command: Vec<OsString>,
    },
    /// Check and run specs: TOML files with a command, a grid and the runs per cell.
    ///
    /// The format is in `poet-eval schema`, under input.spec.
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
    /// A name the store does not hold is refused with the names it does (`poet-eval measurement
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
    /// Lists the ten newest jobs, or shows one job named by its id. Each line gives the job's
    /// state, how many runs of its batch completed, the spec, the last line of its log, and its
    /// batch.
    Status {
        /// A job's id, as `spec run --background` printed it.
        job: Option<String>,
        /// List every job, not only the ten newest.
        #[arg(long, conflicts_with = "job")]
        all: bool,
    },
    /// Compare two groups of one observation, and say whether the difference is noise.
    ///
    /// `--a` is the baseline; the difference is `b` minus `a`. A name the store does not hold is
    /// refused with the names it does (`poet-eval measurement list` shows them all).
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
        /// Read every run, including those that failed (`completed` false). Without it, failed runs
        /// are left out of every observation but `completed`, and each group says how many
        /// (`not_completed`).
        #[arg(long)]
        include_failed: bool,
        /// Exit 3 unless the verdict names this group, one of --a and --b, as better: for numbers
        /// and predictions the better side, when the difference is beyond the noise; for flags the
        /// side with the larger share of true, when p is at most 0.05. The comparison is printed
        /// either way; a verdict within the noise is not met.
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
pub(crate) enum MeasurementAction {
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

/// The actions on specs.
#[derive(Subcommand)]
pub(crate) enum SpecAction {
    /// Check a spec and list its cells, with their commands; runs nothing.
    ///
    /// Each cell is shown with its command, service, copies and predictors. The spec format is in
    /// `poet-eval schema`, under input.spec.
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
    ///   without them, the command prints a run (`poet-eval schema`, under input.run).
    /// - The batch's id is printed; `--batch ID` or `--batch last` reads its runs back.
    /// - Progress goes to standard error. Ctrl-C stops what is running and exits 130.
    ///
    /// The spec format is in `poet-eval schema`, under input.spec.
    Run {
        /// The spec file (TOML).
        file: PathBuf,
        /// Start the run as a process of its own and return; `poet-eval status` follows it.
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

/// The filters of `list` and `measurement list`: any measurement, or one.
#[derive(Args, Clone)]
pub(crate) struct ListFilter {
    /// Only runs of this measurement.
    #[arg(long)]
    pub(crate) measurement: Option<String>,
    /// Only runs in this group.
    #[arg(long)]
    pub(crate) group: Option<String>,
    #[command(flatten)]
    pub(crate) narrow: CommonNarrowArgs,
}

/// The filters of `report`: one required measurement and optional single group.
#[derive(Args, Clone)]
pub(crate) struct MeasurementFilter {
    /// Include resolved filters and per-group evidence counts in the result.
    #[arg(long)]
    pub(crate) selection: bool,
    /// The measurement whose runs are read.
    #[arg(long)]
    pub(crate) measurement: String,
    /// Only runs in this group.
    #[arg(long)]
    pub(crate) group: Option<String>,
    #[command(flatten)]
    pub(crate) narrow: CommonNarrowArgs,
}

/// The filters of `summary`: one required measurement and repeatable `--group`.
#[derive(Args, Clone)]
pub(crate) struct SummaryFilter {
    /// Include resolved filters and per-group evidence counts in the result.
    #[arg(long)]
    pub(crate) selection: bool,
    /// The measurement whose runs are read.
    #[arg(long)]
    pub(crate) measurement: String,
    /// Only runs in this group. Can be repeated.
    #[arg(long = "group", value_name = "GROUP")]
    pub(crate) groups: Vec<String>,
    #[command(flatten)]
    pub(crate) narrow: CommonNarrowArgs,
}

/// The filters of `compare`: `--a` and `--b` choose the two groups, so `--group` is omitted.
#[derive(Args, Clone)]
pub(crate) struct CompareFilter {
    /// Include resolved filters and per-group evidence counts in the result.
    #[arg(long)]
    pub(crate) selection: bool,
    /// The measurement whose runs are read.
    #[arg(long)]
    pub(crate) measurement: String,
    #[command(flatten)]
    pub(crate) narrow: CommonNarrowArgs,
}

#[derive(Args, Clone, Default)]
pub(crate) struct CommonNarrowArgs {
    /// Only runs with this condition, as KEY=VALUE. Can be repeated.
    #[arg(long = "condition", value_name = "KEY=VALUE")]
    pub(crate) conditions: Vec<String>,
    /// Only runs of one batch (one `spec run`): its id, or `last` for the batch of the measurement's
    /// newest run.
    #[arg(long)]
    pub(crate) batch: Option<String>,
    /// Leave out runs that carry this tag. Can be repeated.
    #[arg(long = "without-tag", value_name = "TAG")]
    pub(crate) without_tags: Vec<String>,
}

/// The filter a command asked for, whatever flags it came from.
#[derive(Clone, Default)]
pub(crate) struct FilterArgs {
    pub(crate) measurement: Option<String>,
    pub(crate) groups: Vec<String>,
    pub(crate) narrow: CommonNarrowArgs,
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

pub(crate) struct ActiveWorker {
    pub(crate) worker: jobs::Worker,
    pub(crate) _hold: Option<FsHold>,
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => return parse_failure(error, wants_json(std::env::args_os())),
    };
    let as_json = cli.json;
    let mut active_worker: Option<ActiveWorker> = None;
    match cmd::run(cli, &mut active_worker) {
        Ok(answer) => {
            let code = render::write_answer_code(&answer);
            let _ = io::stderr().flush();
            if let Some(active) = active_worker {
                if let Err(error) = active.worker.finish(code) {
                    let _ = writeln!(
                        io::stderr(),
                        "poet-eval: could not publish job completion: {error}"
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
                let code = render::write_answer_code(answer);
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
                        "poet-eval: could not publish job completion: {finish_err}"
                    );
                    let _ = io::stderr().flush();
                }
            }
            ExitCode::from(code)
        }
    }
}

/// One line on standard error: `poet-eval: <message>`, or a JSON object with the error's code.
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
        format!("poet-eval: {error}")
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
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => render::write_out(&error.to_string()),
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
        "MiB" | "mib" => 1_024 * 1024,
        "G" | "GB" => 1_000_000_000,
        "GiB" | "gib" => 1_024 * 1024 * 1024,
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

pub(crate) fn parse_conditions(items: &[String]) -> Result<Conditions, CliError> {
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

pub(crate) fn read_input(file: Option<PathBuf>) -> Result<String, CliError> {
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
            .filter(|line| line.trim_start().starts_with("poet-eval "))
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
        check(&Cli::command(), "poet-eval");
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
}
