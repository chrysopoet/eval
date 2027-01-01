//! The `poet-eval` command: records runs, lists and shows them, and summarises and compares groups.
//! It follows the command-line rules of principle 0005: results on standard output, everything else
//! on standard error, and `--json` for scripts.

mod args;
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

use clap::Parser;
use poet_workspace_fs::FsHold;

pub(crate) use args::{
    parse_conditions, Cli, Command, CommonNarrowArgs, CompareArgs, FilterArgs, ListFilter,
    MeasurementAction, ReportArgs, SpecAction, SummaryArgs,
};
use error::CliError;

/// Default maximum candidate rows a read command may scan before refusing (0 disables).
pub(crate) const DEFAULT_MAX_SCAN_ROWS: usize = 5_000_000;
/// Default maximum approximate heap memory a read command may retain (256 MiB; 0 disables).
pub(crate) const DEFAULT_MAX_MEMORY_BYTES: usize = 256 * 1024 * 1024;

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
