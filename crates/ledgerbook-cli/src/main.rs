//! The `ledgerbook` command: records runs, lists and shows them, and summarises and compares groups.

mod error;
mod location;
mod output;

use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Args, Parser, Subcommand};
use ledgerbook::domain::{Conditions, Run, RunId};
use ledgerbook::store::{record, Filter, RunStore};
use ledgerbook::summary::{self, GroupSummary, NumberSummary};
use ledgerbook_json as json;
use ledgerbook_sqlite::SqliteStore;

use error::CliError;

#[derive(Parser)]
#[command(
    name = "ledgerbook",
    version,
    about = "Record, keep and compare measurements"
)]
struct Cli {
    /// The store file. By default: ~/.chrysopoet/ledgerbook/<workspace>/ledgerbook.db, where the
    /// workspace is the name of the directory the command is run from.
    #[arg(long, global = true, env = "LEDGERBOOK_DB")]
    db: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Record one run from JSON, read from a file or from stdin.
    Record {
        /// The JSON file with the run. Stdin when omitted.
        #[arg(long)]
        file: Option<PathBuf>,
        /// A condition as KEY=VALUE. It overrides the run's own conditions.
        #[arg(long = "condition", value_name = "KEY=VALUE")]
        conditions: Vec<String>,
    },
    /// List runs.
    List(FilterArgs),
    /// Show one run as JSON.
    Show { id: i64 },
    /// Summarise one observation, one line per group. Needs --measurement.
    Summary {
        #[arg(long)]
        observation: String,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// Compare two groups of one observation. Needs --measurement.
    Compare {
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
    },
}

#[derive(Args)]
struct FilterArgs {
    #[arg(long)]
    measurement: Option<String>,
    #[arg(long)]
    group: Option<String>,
    #[arg(long = "condition", value_name = "KEY=VALUE")]
    conditions: Vec<String>,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("ledgerbook: {error}");
            ExitCode::from(error.exit_code())
        }
    }
}

fn run(cli: Cli) -> Result<String, CliError> {
    let mut store = SqliteStore::open(&store_file(cli.db)?)?;
    match cli.command {
        Command::Record { file, conditions } => {
            let text = read_input(file)?;
            let mut data = json::run_data_from_json(&text, now_ms()?)?;
            data.conditions = layered(
                auto_conditions(),
                data.conditions,
                parse_conditions(&conditions)?,
            );
            let id = record(&mut store, data)?;
            Ok(format!("recorded run {}\n", id.0))
        }
        Command::List(filter) => {
            let runs = store.list(&filter_from(&filter)?)?;
            Ok(output::list(&runs))
        }
        Command::Show { id } => {
            let run = store.get(RunId(id))?;
            let text = serde_json::to_string_pretty(&json::run_to_json(&run))
                .expect("a JSON value always serialises");
            Ok(format!("{text}\n"))
        }
        Command::Summary {
            observation,
            filter,
        } => {
            let runs = measurement_runs(&store, &filter)?;
            Ok(output::summary(&summary::summarise(&runs, &observation)?))
        }
        Command::Compare {
            observation,
            a,
            b,
            filter,
        } => {
            let runs = measurement_runs(&store, &filter)?;
            let groups = summary::summarise(&runs, &observation)?;
            let (group_a, number_a) = find_numeric(&groups, &a)?;
            let (group_b, number_b) = find_numeric(&groups, &b)?;
            Ok(output::compare(group_a, group_b, number_a, number_b))
        }
    }
}

/// The store file: the one asked for, else the workspace's default. Its directory is created.
fn store_file(asked_for: Option<PathBuf>) -> Result<PathBuf, CliError> {
    let path = match asked_for {
        Some(path) => path,
        None => location::default_store_path()?,
    };
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(CliError::DataDir)?;
    }
    Ok(path)
}

fn find_numeric<'a>(
    groups: &'a [GroupSummary],
    key: &str,
) -> Result<(&'a GroupSummary, &'a NumberSummary), CliError> {
    let group = groups
        .iter()
        .find(|group| group.key == key)
        .ok_or_else(|| CliError::NoSuchGroup(key.to_string()))?;
    let number = group
        .number
        .as_ref()
        .ok_or_else(|| CliError::NotNumeric(key.to_string()))?;
    Ok((group, number))
}

/// The runs of one measurement. Summaries always need one measurement: observations of different
/// measurements are not comparable.
fn measurement_runs(store: &impl RunStore, filter: &FilterArgs) -> Result<Vec<Run>, CliError> {
    if filter.measurement.is_none() {
        return Err(CliError::Usage(
            "--measurement is required for summary and compare".into(),
        ));
    }
    Ok(store.list(&filter_from(filter)?)?)
}

fn filter_from(args: &FilterArgs) -> Result<Filter, CliError> {
    Ok(Filter {
        measurement: args.measurement.clone(),
        group: args.group.clone(),
        conditions: parse_conditions(&args.conditions)?,
    })
}

/// Conditions from later layers override earlier ones: the machine's own, then the run's, then flags.
fn layered(mut base: Conditions, from_run: Conditions, from_flags: Conditions) -> Conditions {
    base.extend(from_run);
    base.extend(from_flags);
    base
}

fn auto_conditions() -> Conditions {
    [
        ("os", std::env::consts::OS),
        ("arch", std::env::consts::ARCH),
        ("ledgerbook_version", env!("CARGO_PKG_VERSION")),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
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

fn now_ms() -> Result<i64, CliError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| CliError::Clock)?;
    i64::try_from(elapsed.as_millis()).map_err(|_| CliError::Clock)
}
