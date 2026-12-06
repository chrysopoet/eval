//! The `ledgerbook` command: records runs, lists and shows them, and summarises and compares groups.
//! It follows the command-line rules of principle 0005: results on standard output, everything else
//! on standard error, and `--json` for scripts.

mod error;
mod jobs;
mod output;
mod schema;

use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ampoule_process::System;
use clap::{Args, Parser, Subcommand};
use ledgerbook::domain::{layer_conditions, Conditions, Run, RunId};
use ledgerbook::error::SummaryError;
use ledgerbook::store::{record, Filter, RunStore};
use ledgerbook::summary::{self, GroupSummary, Runs};
use ledgerbook_json as json;
use ledgerbook_run::{machine_conditions, machine_details};
use ledgerbook_runner::{Runner, RunnerError};
use ledgerbook_spec::{sha256_hex, Spec};
use ledgerbook_sqlite::SqliteStore;

use error::CliError;
use output::Answer;
use workroom_fs::FsHold;

/// The exit code when standard output is closed before everything was written (principle 0005).
const EXIT_OUTPUT_CLOSED: u8 = 141;

/// The root help ends with this: what the product is for, and how to start. A test checks that each
/// command in it is a real command, so it cannot go stale unseen.
const START_HERE: &str =
    "Start here: a measurement is a spec, a TOML file with a command, a grid of parameters
and the runs per cell. Every run is kept, with its conditions.

  workroom init --name NAME                      one workspace for each project
  ledgerbook spec check bench.toml               list the cells; runs nothing
  ledgerbook spec run bench.toml                 run every cell and record every run
  ledgerbook summary --measurement M --observation OBSERVATION
  ledgerbook compare --measurement M --observation OBSERVATION --a GROUP --b GROUP
  ledgerbook report --measurement M --observation OBSERVATION --batch last --markdown

`ledgerbook schema` prints the formats (the spec, a run, every --json output) and the
observations that every spec run records.";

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
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Record one run from JSON, read from a file or from standard input. The format is in
    /// `ledgerbook schema`, under input.
    Record {
        /// The JSON file with the run. Standard input when omitted.
        #[arg(long)]
        file: Option<PathBuf>,
        /// A condition as KEY=VALUE. It overrides the run's own conditions.
        #[arg(long = "condition", value_name = "KEY=VALUE")]
        conditions: Vec<String>,
    },
    /// Run a measurement command and record the run it prints as JSON on standard output, in the
    /// format `record` reads (see `ledgerbook schema`). Nothing is recorded if the command fails.
    /// Write the command after `--`; its standard error is shown.
    Run {
        /// A condition as KEY=VALUE. It overrides the run's own conditions.
        #[arg(long = "condition", value_name = "KEY=VALUE")]
        conditions: Vec<String>,
        /// The program and its arguments.
        #[arg(last = true, required = true, value_name = "COMMAND")]
        command: Vec<std::ffi::OsString>,
    },
    /// Check and run measurement specs: a TOML file that names a command, a grid of parameters and
    /// the runs per cell (ADR 0006). The format is in `ledgerbook schema`, under spec.
    Spec {
        #[command(subcommand)]
        action: SpecAction,
    },
    /// Print the JSON Schema of the run input and of every --json output. Always JSON, so a script
    /// or a model can read the interface from the program itself.
    Schema,
    /// List runs, the newest 1000 unless --limit or --all says otherwise. When runs are left out,
    /// the standard error says so, and with --json `truncated` is true.
    List {
        #[command(flatten)]
        filter: FilterArgs,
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
    /// Summarise one observation, one line per group. Needs --measurement.
    Summary {
        /// The observation to summarise.
        #[arg(long)]
        observation: String,
        #[command(flatten)]
        filter: FilterArgs,
        /// Read every run, including those that failed (`passed` false). Without it, failed runs are
        /// left out of every observation but `passed`, and each group says how many (`not_passed`).
        #[arg(long)]
        include_failed: bool,
    },
    /// One row per group of one observation: the count, the median, the range and the unit, and,
    /// against --baseline, the difference in percent and whether the spreads overlap; drift within a
    /// group is flagged (ADR 0026). With --markdown, a Markdown table. Needs --measurement.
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
        filter: FilterArgs,
        /// Read every run, including those that failed (`passed` false).
        #[arg(long)]
        include_failed: bool,
    },
    /// Put a tag on runs, or take it off with --remove (ADR 0026). A tag leaves a run as it is;
    /// --without-tag leaves tagged runs out of list, summary, compare and report.
    Tag {
        /// The tag: a name of letters, digits, `_`, `-` and `.`.
        #[arg(long)]
        tag: String,
        /// Take the tag off instead.
        #[arg(long)]
        remove: bool,
        /// The runs' ids, as `list` prints them.
        #[arg(value_name = "RUN")]
        ids: Vec<i64>,
        /// Every run of this batch, as `--batch` of list names it: an id, or `last`.
        #[arg(long)]
        batch: Option<String>,
        /// With --batch last: the measurement whose last batch is meant.
        #[arg(long)]
        measurement: Option<String>,
    },
    /// Remove runs, by id or by batch (ADR 0026). On a terminal the user types the number of runs to
    /// confirm; --yes skips that. Without a terminal and without --yes nothing is removed (exit 2).
    Rm {
        /// The runs' ids, as `list` prints them.
        #[arg(value_name = "RUN")]
        ids: Vec<i64>,
        /// Every run of this batch: an id, or `last`.
        #[arg(long)]
        batch: Option<String>,
        /// With --batch last: the measurement whose last batch is meant.
        #[arg(long)]
        measurement: Option<String>,
        /// Remove without asking.
        #[arg(long)]
        yes: bool,
    },
    /// The jobs `spec run --background` started, or one of them: running or finished, its exit
    /// code, its last line of progress and how many runs passed.
    Status {
        /// A job's id, as `spec run --background` printed it.
        job: Option<String>,
    },
    /// Compare two groups of one observation. Needs --measurement.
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
        filter: FilterArgs,
        /// Read every run, including those that failed (`passed` false). Without it, failed runs are
        /// left out of every observation but `passed`, and each group says how many (`not_passed`).
        #[arg(long)]
        include_failed: bool,
    },
}

#[derive(Args, Clone)]
struct FilterArgs {
    /// Only runs of this measurement.
    #[arg(long)]
    measurement: Option<String>,
    /// Only runs in this group.
    #[arg(long)]
    group: Option<String>,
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

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => return parse_failure(error, wants_json(std::env::args_os())),
    };
    let as_json = cli.json;
    let (code, exit) = match run(cli) {
        Ok(answer) => {
            let exit = write_out(&if as_json {
                output::json_text(&answer.json)
            } else {
                answer.text
            });
            (0, exit)
        }
        Err(error) => {
            report(&error, as_json);
            (error.exit_code(), ExitCode::from(error.exit_code()))
        }
    };
    // A background job (ADR 0026) says that it ended, and how.
    jobs::finish_if_job(code);
    exit
}

/// Writes the result. A closed output, as when piped into `head`, is exit code 141, not a crash.
fn write_out(text: &str) -> ExitCode {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
            ExitCode::from(EXIT_OUTPUT_CLOSED)
        }
        Err(error) => {
            let _ = writeln!(
                io::stderr(),
                "ledgerbook: could not write the result: {error}"
            );
            ExitCode::from(1)
        }
    }
}

/// One line on standard error: `ledgerbook: <message>`, or a JSON object with the error's code.
fn report(error: &CliError, as_json: bool) {
    let line = if as_json {
        serde_json::json!({ "error": { "code": error.code(), "message": error.to_string() } })
            .to_string()
    } else {
        format!("ledgerbook: {error}")
    };
    let _ = writeln!(io::stderr(), "{line}");
}

/// Help and the version go to standard output with exit code 0. A usage error is reported like any
/// other error: one line, exit code 2.
/// Whether `--json` appears before `--` on the command line. Read from the arguments, not from
/// clap, so a usage error is reported as JSON even when clap cannot make sense of the rest.
fn wants_json(args: impl Iterator<Item = OsString>) -> bool {
    args.skip(1)
        .take_while(|arg| arg != "--")
        .any(|arg| arg == "--json")
}

fn parse_failure(error: clap::Error, as_json: bool) -> ExitCode {
    use clap::error::ErrorKind;
    match error.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => write_out(&error.to_string()),
        kind => {
            let rendered = error.to_string();
            let first = rendered
                .lines()
                .next()
                .unwrap_or("")
                .trim_start_matches("error:")
                .trim();
            let message = if kind == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
                || first.is_empty()
            {
                "a command is needed; see --help".to_string()
            } else {
                format!("{first}; see --help")
            };
            report(&CliError::Usage(message), as_json);
            ExitCode::from(2)
        }
    }
}

fn run(cli: Cli) -> Result<Answer, CliError> {
    let Cli { db, command, .. } = cli;
    // The hold on the store's workspace lasts until the command ends.
    let hold: std::cell::RefCell<Option<FsHold>> = std::cell::RefCell::new(None);
    let open = || -> Result<SqliteStore, CliError> {
        let (file, held) = store_file(db.clone())?;
        *hold.borrow_mut() = held;
        Ok(SqliteStore::open(&file)?)
    };
    match command {
        Command::Spec { action } => spec_command(action, &open, db.as_deref()),
        Command::Report {
            observation,
            baseline,
            markdown,
            filter,
            include_failed,
        } => {
            let store = open()?;
            let runs = measurement_runs(&store, &filter)?;
            if let Some(base) = &baseline {
                if !runs
                    .iter()
                    .any(|run| run.data.group.as_deref() == Some(base))
                {
                    return Err(CliError::NoSuchGroup(base.clone()));
                }
            }
            let rows = ledgerbook::workflow::report(
                &runs,
                &observation,
                which_runs(include_failed),
                baseline.as_deref(),
            )?;
            for row in rows.iter().filter(|row| row.drifted == Some(true)) {
                eprintln!(
                    "ledgerbook: group '{}' drifted: its earlier and later runs do not overlap",
                    row.summary.key
                );
            }
            Ok(output::report(
                &observation,
                baseline.as_deref(),
                &rows,
                markdown,
            ))
        }
        Command::Tag {
            tag,
            remove,
            ids,
            batch,
            measurement,
        } => {
            ledgerbook::domain::check_name(&tag)
                .map_err(|_| CliError::Usage(format!("'{tag}' is not a tag name")))?;
            let mut store = open()?;
            let ids = chosen_runs(&store, ids, batch, measurement)?;
            let changed = if remove {
                store.untag(&ids, &tag)?
            } else {
                store.tag(&ids, &tag)?
            };
            Ok(output::tagged(&tag, remove, ids.len(), changed))
        }
        Command::Rm {
            ids,
            batch,
            measurement,
            yes,
        } => {
            let mut store = open()?;
            let ids = chosen_runs(&store, ids, batch, measurement)?;
            if !yes && !confirmed(ids.len())? {
                return Err(CliError::NotConfirmed);
            }
            let removed = store.delete(&ids)?;
            Ok(output::removed(removed))
        }
        Command::Status { job } => {
            let (file, _hold) = store_file(db.clone())?;
            let dir = jobs::dir(&file);
            match job {
                Some(id) => Ok(output::job(&jobs::read(&dir, &id)?)),
                None => Ok(output::jobs(&jobs::list(&dir)?)),
            }
        }
        Command::Record { file, conditions } => {
            let mut store = open()?;
            let text = read_input(file)?;
            let mut data = json::run_data_from_json(&text, now_ms()?)?;
            data.conditions = layer_conditions(
                machine_conditions(),
                data.conditions,
                parse_conditions(&conditions)?,
            );
            Ok(output::recorded(record(&mut store, data)?))
        }
        Command::Run {
            conditions,
            command,
        } => {
            // Flags are checked before the command starts, so a bad flag runs nothing.
            let from_flags = parse_conditions(&conditions)?;
            let program = System::new(interrupt_flag());
            let mut data = ledgerbook_run::measure(&program, &command, now_ms()?)?;
            let mut store = open()?;
            data.conditions = layer_conditions(machine_conditions(), data.conditions, from_flags);
            Ok(output::recorded(record(&mut store, data)?))
        }
        Command::Schema => Ok(Answer {
            text: output::json_text(&schema::document()),
            json: schema::document(),
        }),
        Command::List { filter, limit, all } => {
            let store = open()?;
            let filter = resolve_batch(&store, filter)?;
            let shown = if all {
                None
            } else {
                Some(limit.map_or(DEFAULT_LIST_LIMIT, |n| {
                    usize::try_from(n).unwrap_or(usize::MAX)
                }))
            };
            let mut filter = filter_from(&filter)?;
            // One more than will be shown, to know whether any run is left out.
            filter.limit = shown.map(|n| n.saturating_add(1));
            let mut runs = store.list(&filter)?;
            let truncated = shown.is_some_and(|n| runs.len() > n);
            if truncated {
                runs.remove(0);
                eprintln!(
                    "ledgerbook: showing the newest {} runs; more match. Use --limit N or --all",
                    runs.len()
                );
            }
            let tags = runs
                .iter()
                .map(|run| store.tags_of(run.id))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(output::runs(&runs, &tags, truncated))
        }
        Command::Show { id } => {
            let store = open()?;
            let run = store.get(RunId(id))?;
            let tags = store.tags_of(run.id)?;
            Ok(output::run(&run, &tags))
        }
        Command::Summary {
            observation,
            filter,
            include_failed,
        } => {
            let store = open()?;
            let runs = measurement_runs(&store, &filter)?;
            Ok(output::summary(
                &observation,
                &summary::summarise(&runs, &observation, which_runs(include_failed))?,
            ))
        }
        Command::Compare {
            observation,
            a,
            b,
            filter,
            include_failed,
        } => {
            let store = open()?;
            let runs = measurement_runs(&store, &filter)?;
            let groups = summary::summarise(&runs, &observation, which_runs(include_failed))?;
            let group_a = find_group(&groups, &a)?;
            let group_b = find_group(&groups, &b)?;
            let compared = summary::compare_groups(&observation, group_a, group_b)
                .map_err(|error| not_comparable(error, group_a, group_b))?;
            Ok(output::comparison(
                &observation,
                group_a,
                group_b,
                &compared,
            ))
        }
    }
}

/// The store file: the one asked for, else the one of the workspace, with the hold on that workspace.
/// Its directory is created.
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

fn which_runs(include_failed: bool) -> Runs {
    if include_failed {
        Runs::All
    } else {
        Runs::Passed
    }
}

fn find_group<'a>(groups: &'a [GroupSummary], key: &str) -> Result<&'a GroupSummary, CliError> {
    groups
        .iter()
        .find(|group| group.key == key)
        .ok_or_else(|| CliError::NoSuchGroup(key.to_string()))
}

/// The library's refusal of a group that cannot be compared, with the group's name and the count
/// of runs left out, so the command can say what to do: pass `--include-failed`.
fn not_comparable(error: SummaryError, a: &GroupSummary, b: &GroupSummary) -> CliError {
    let side = if a.number.is_none() && a.predicted.is_none() {
        a
    } else {
        b
    };
    match error {
        SummaryError::NotNumeric(_) | SummaryError::NoFigures(_) => {
            CliError::NotNumeric(side.key.clone(), side.not_passed)
        }
        other => CliError::Summary(other),
    }
}

/// The runs of one measurement. Summaries always need one measurement: observations of different
/// measurements are not comparable.
fn measurement_runs(store: &impl RunStore, filter: &FilterArgs) -> Result<Vec<Run>, CliError> {
    if filter.measurement.is_none() {
        return Err(CliError::Usage(
            "--measurement is required for summary, compare and report".into(),
        ));
    }
    let filter = resolve_batch(store, FilterArgs { ..filter.clone() })?;
    Ok(store.list(&filter_from(&filter)?)?)
}

fn filter_from(args: &FilterArgs) -> Result<Filter, CliError> {
    let mut conditions = parse_conditions(&args.conditions)?;
    if let Some(batch) = &args.batch {
        conditions.insert(ledgerbook::workflow::BATCH.to_string(), batch.clone());
    }
    Ok(Filter {
        measurement: args.measurement.clone(),
        group: args.group.clone(),
        conditions,
        limit: None,
        without_tags: args.without_tags.clone(),
    })
}

/// The filter with `--batch last` replaced by the batch of the newest run that the rest of the
/// filter selects (the core's rule).
fn resolve_batch(store: &impl RunStore, mut args: FilterArgs) -> Result<FilterArgs, CliError> {
    if args.batch.as_deref() == Some("last") {
        let without = FilterArgs {
            batch: None,
            ..args.clone()
        };
        let runs = store.list(&filter_from(&without)?)?;
        args.batch = Some(ledgerbook::workflow::latest_batch(&runs).ok_or(CliError::NoBatch)?);
    }
    Ok(args)
}

/// The runs a `tag` or `rm` names: the ids given, and every run of `--batch`.
fn chosen_runs(
    store: &impl RunStore,
    ids: Vec<i64>,
    batch: Option<String>,
    measurement: Option<String>,
) -> Result<Vec<RunId>, CliError> {
    let mut chosen: Vec<RunId> = ids.into_iter().map(RunId).collect();
    if let Some(batch) = batch {
        let args = resolve_batch(
            store,
            FilterArgs {
                measurement,
                group: None,
                conditions: vec![],
                batch: Some(batch),
                without_tags: vec![],
            },
        )?;
        chosen.extend(store.list(&filter_from(&args)?)?.iter().map(|run| run.id));
    }
    chosen.sort_unstable();
    chosen.dedup();
    if chosen.is_empty() {
        return Err(CliError::Usage(
            "name the runs: their ids, or --batch".into(),
        ));
    }
    Ok(chosen)
}

/// Asks, on a terminal, for the number of runs to be typed. Without a terminal nothing is asked,
/// and nothing is confirmed.
fn confirmed(count: usize) -> Result<bool, CliError> {
    if !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
        return Ok(false);
    }
    eprint!("ledgerbook: type {count} to remove {count} runs: ");
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(answer.trim() == count.to_string())
}

/// How many runs `list` shows unless told otherwise. Listing every run of a large store holds all of
/// them in memory: 934 MiB at 100,000 runs (ADR 0010).
const DEFAULT_LIST_LIMIT: usize = 1000;

/// The actions on specs.
#[derive(Subcommand)]
enum SpecAction {
    /// Check a spec and list its cells, with each cell's command, service, copies and predictors.
    /// Runs nothing. The spec format is in `ledgerbook schema`, under spec.
    Check {
        /// The spec file (TOML).
        file: PathBuf,
    },
    /// Run every cell of a spec: its warm-up runs, then its recorded runs, cell by cell or as its
    /// `order` says. Its `setup` runs once first, its `prepare` and `cleanup` around every run, and
    /// none of them is timed (ADR 0026). Every run records its batch, which --batch selects later. Each run is stored as it
    /// finishes, and progress goes to standard error. A run that does not pass is recorded too. A
    /// `[service]` in the spec is started before the command and stopped after it, and each
    /// `[[prediction]]` runs its predictor before the run. With `copies = N` (or a grid parameter
    /// `copies`), each run starts N copies of the command at once and records one run for them. With
    /// `[[observe]]` entries, the command's output is read as any JSON, and each entry's JSON Pointer
    /// names a value to record; without them, the command prints a run. Ctrl-C stops what is running
    /// and exits 130. The spec format is in `ledgerbook schema`, under spec.
    Run {
        /// The spec file (TOML).
        file: PathBuf,
        /// Start the run as a process of its own and return; `ledgerbook status` follows it.
        #[arg(long)]
        background: bool,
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
    open: &dyn Fn() -> Result<SqliteStore, CliError>,
    db: Option<&Path>,
) -> Result<Answer, CliError> {
    match action {
        SpecAction::Check { file } => {
            let (spec, _) = load_spec(&file)?;
            let described = spec
                .cells()?
                .iter()
                .map(|cell| spec.describe(cell))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(output::spec_checked(
                &spec.measurement,
                spec.warmup,
                spec.repeat,
                described,
            ))
        }
        SpecAction::Run {
            file,
            background: true,
        } => {
            load_spec(&file)?;
            let (store, _hold) = store_file(db.map(Path::to_path_buf))?;
            let job = jobs::start(&jobs::dir(&store), &store, &file)?;
            Ok(output::job_started(&job))
        }
        SpecAction::Run {
            file,
            background: false,
        } => {
            let (spec, text) = load_spec(&file)?;
            let mut store = open()?;
            // The clock is read once here, so a clock that cannot be read is reported, not hidden.
            now_ms()?;
            let clock = || now_ms().unwrap_or_default();
            let interrupted = interrupt_flag();
            let program = System::new(interrupted.clone());
            let is_interrupted = || interrupted.load(Ordering::SeqCst);
            let mut machine = machine_conditions();
            machine.extend(machine_details(&program));
            let (batch, seed) = jobs::new_batch(now_ms()?);
            let spec_dir = fs::canonicalize(&file)
                .ok()
                .and_then(|path| path.parent().map(Path::to_path_buf));
            let runner = Runner {
                program: &program,
                clock: &clock,
                machine,
                spec_sha256: sha256_hex(text.as_bytes()),
                http: &ledgerbook_http::System,
                poll: READY_POLL,
                interrupted: &is_interrupted,
                batch: batch.clone(),
                seed,
                spec_dir,
            };
            eprintln!("batch {batch}");
            let recorded = runner
                .run(&spec, &mut store, &mut |line| eprintln!("{line}"))
                .map_err(runner_error)?;
            Ok(output::spec_run(&recorded, &batch))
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

/// How long the runner waits between two requests to a service's `ready` URL.
const READY_POLL: Duration = Duration::from_millis(100);

/// A flag that is set when the user interrupts with Ctrl-C (or the process is asked to end). The
/// commands that start programs watch it, stop what they started, and exit 130 (ADR 0008).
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

fn parse_conditions(items: &[String]) -> Result<Conditions, CliError> {
    items
        .iter()
        .map(|item| match item.split_once('=') {
            Some((key, value)) if !key.is_empty() => Ok((key.to_string(), value.to_string())),
            _ => Err(CliError::Usage(format!(
                "condition '{item}' must be KEY=VALUE"
            ))),
        })
        .collect()
}

fn read_input(file: Option<PathBuf>) -> Result<String, CliError> {
    match file {
        Some(path) => Ok(fs::read_to_string(path)?),
        None => {
            let mut text = String::new();
            io::stdin().read_to_string(&mut text)?;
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
}
