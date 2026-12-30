//! Startup hooks (`setup`, `conditions_from`, `digests`, git provenance), per-cell plans,
//! untimed `prepare`/`cleanup` steps, and process-start helpers.

use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::time::Duration;

use ledgerbook::domain::Conditions;
use ledgerbook::workflow::{Order, BATCH};
use ledgerbook_run::command_line;
use ledgerbook_spec::{sha256_reader, BodySource, Cell, CellRequest, Spec, SpecError};
use sequester::{Execution, Start};

use crate::{Body, Request, Runner, RunnerError};

/// The largest body file the runner reads: 64 MiB (ADR 23x5).
pub const MAX_BODY_FILE: u64 = 64 * 1_048_576;

/// What one spec's runs share, read before the first run (ADR yufv).
pub(crate) struct Shared {
    /// The conditions read at the start, and the runner's own: batch, order, seed.
    pub(crate) conditions: Conditions,
}

/// Pre-expanded per-cell configuration cached across warm-up runs and repeats.
pub(crate) struct CellPlan {
    pub(crate) position: usize,
    pub(crate) argv: Option<Vec<OsString>>,
    pub(crate) command_line: Option<String>,
    pub(crate) env: Vec<(String, String)>,
    pub(crate) prepare: Option<Vec<OsString>>,
    pub(crate) cleanup: Option<Vec<OsString>>,
    pub(crate) service_command: Option<Vec<OsString>>,
    pub(crate) service_line: Option<String>,
    request_template: Option<CellRequest>,
    cached_request: Option<Result<Request, String>>,
    pub(crate) body_file: Option<String>,
    pub(crate) group: Option<String>,
    pub(crate) conditions: Conditions,
    pub(crate) copies: Option<u32>,
    pub(crate) predictions: Vec<(String, Vec<OsString>, String)>,
}

impl CellPlan {
    pub(crate) fn build(spec: &Spec, position: usize, cell: &Cell) -> Result<Self, SpecError> {
        let argv = spec.command_for(cell)?.map(to_os);
        let cmd_line = argv.as_deref().map(command_line);
        let env = spec.env_for(cell)?;
        let prepare = spec.prepare_for(cell)?.map(to_os);
        let cleanup = spec.cleanup_for(cell)?.map(to_os);
        let service_command = spec.service_command_for(cell)?.map(to_os);
        let service_line = service_command.as_deref().map(command_line);
        let request_template = spec.request_for(cell)?;
        let body_file = request_template
            .as_ref()
            .and_then(CellRequest::body_file)
            .map(str::to_string);
        let group = spec.group_for(cell)?;
        let conditions = spec.conditions_for(cell);
        let copies = spec.copies_for(cell)?;
        let mut predictions = Vec::with_capacity(spec.predictions.len());
        for prediction in &spec.predictions {
            let cmd = to_os(prediction.command_for(cell)?);
            let line = command_line(&cmd);
            predictions.push((prediction.condition(), cmd, line));
        }
        Ok(Self {
            position,
            argv,
            command_line: cmd_line,
            env,
            prepare,
            cleanup,
            service_command,
            service_line,
            request_template,
            cached_request: None,
            body_file,
            group,
            conditions,
            copies,
            predictions,
        })
    }

    pub(crate) fn request(&mut self) -> Option<Result<&Request, &str>> {
        if self.cached_request.is_none() {
            let template = self.request_template.as_ref()?;
            self.cached_request = Some(with_bytes(template));
        }
        self.cached_request
            .as_ref()
            .map(|res| res.as_ref().map_err(String::as_str))
    }
}

impl Runner<'_> {
    /// What runs once before the first run (ADR yufv): the source's conditions, the spec's
    /// `conditions_from` and `digests`, then its `setup`. Any failure but the source's stops the
    /// spec before anything is recorded.
    pub(crate) fn start(
        &self,
        spec: &Spec,
        order: Order,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Shared, RunnerError> {
        if (self.interrupted)() {
            return Err(RunnerError::Interrupted);
        }
        let mut conditions = Conditions::new();
        conditions.insert(BATCH.to_string(), self.batch.clone());
        conditions.insert("order".to_string(), order.name().to_string());
        if let Order::Shuffled { seed } = order {
            conditions.insert("order_seed".to_string(), seed.to_string());
        }
        if let Some(dir) = &self.spec_dir {
            let git = |args: &[&str]| -> Result<Option<String>, RunnerError> {
                if (self.interrupted)() {
                    return Err(RunnerError::Interrupted);
                }
                let mut argv: Vec<OsString> = vec!["git".into(), "-C".into(), dir.into()];
                argv.extend(args.iter().map(OsString::from));
                // Quietly: a folder that is not a repository is not an error to show.
                let execution = match Start::from_argv(&argv)
                    .map(|start| start.stderr(sequester::Stderr::Tail))
                    .and_then(|start| self.program.execute(&start, Some(spec.timeout)))
                {
                    Ok(execution) => execution,
                    Err(sequester::Error::Interrupted) => return Err(RunnerError::Interrupted),
                    Err(_) => return Ok(None),
                };
                Ok((execution.code == Some(0)).then(|| {
                    String::from_utf8_lossy(&execution.stdout)
                        .trim()
                        .to_string()
                }))
            };
            if let Some(commit) = git(&["rev-parse", "HEAD"])?.filter(|c| !c.is_empty()) {
                conditions.insert("git_commit".to_string(), commit);
                if let Some(status) = git(&["status", "--porcelain"])? {
                    conditions.insert("git_dirty".to_string(), (!status.is_empty()).to_string());
                }
            }
        }
        if !spec.conditions_from.is_empty() {
            progress(&format!(
                "reading {} conditions_from command(s)",
                spec.conditions_from.len()
            ));
        }
        for (name, argv) in &spec.conditions_from {
            if (self.interrupted)() {
                return Err(RunnerError::Interrupted);
            }
            let execution = Start::from_argv(&to_os(argv.clone()))
                .and_then(|start| self.program.execute(&start, Some(spec.timeout)));
            match execution {
                Err(sequester::Error::Interrupted) => return Err(RunnerError::Interrupted),
                Err(error) => {
                    return Err(RunnerError::SetupFailed(format!(
                        "the command of conditions_from.{name} could not be started: {error}"
                    )))
                }
                Ok(execution) if execution.timed_out || execution.code != Some(0) => {
                    return Err(RunnerError::SetupFailed(format!(
                        "the command of conditions_from.{name} {}",
                        ended(&execution, spec.timeout)
                    )))
                }
                Ok(execution) => {
                    let value = String::from_utf8_lossy(&execution.stdout)
                        .trim()
                        .to_string();
                    conditions.insert(name.clone(), value);
                }
            }
        }
        if !spec.digests.is_empty() {
            progress(&format!("computing {} file digest(s)", spec.digests.len()));
        }
        for (name, path) in &spec.digests {
            if (self.interrupted)() {
                return Err(RunnerError::Interrupted);
            }
            let path = match &self.spec_dir {
                Some(dir) => dir.join(path),
                None => std::path::PathBuf::from(path),
            };
            let mut file = File::open(&path).map_err(|error| {
                RunnerError::SetupFailed(format!(
                    "digests.{name}: {} cannot be read ({error})",
                    path.display()
                ))
            })?;
            let digest = sha256_reader(&mut file).map_err(|error| {
                RunnerError::SetupFailed(format!(
                    "digests.{name}: {} cannot be read ({error})",
                    path.display()
                ))
            })?;
            conditions.insert(format!("{name}_sha256"), digest);
        }
        if let Some(argv) = spec.setup() {
            progress("running setup");
            if (self.interrupted)() {
                return Err(RunnerError::Interrupted);
            }
            let start = Start::from_argv(&to_os(argv)).map_err(|error| {
                RunnerError::SetupFailed(format!("the setup could not be started: {error}"))
            })?;
            let start = with_env(start, &spec.setup_env());
            match self.program.execute(&start, Some(spec.timeout)) {
                Err(sequester::Error::Interrupted) => return Err(RunnerError::Interrupted),
                Err(error) => {
                    return Err(RunnerError::SetupFailed(format!(
                        "the setup could not be started: {error}"
                    )))
                }
                Ok(execution) if execution.timed_out || execution.code != Some(0) => {
                    return Err(RunnerError::SetupFailed(format!(
                        "the setup {}",
                        ended(&execution, spec.timeout)
                    )))
                }
                Ok(_) => {}
            }
        }
        Ok(Shared { conditions })
    }

    /// Runs an untimed step and says why it failed, or `None` when it succeeded. Only an
    /// interruption stops the spec.
    pub(crate) fn step(
        &self,
        what: &str,
        argv: &[OsString],
        env: &[(String, String)],
        limit: Duration,
    ) -> Result<Option<String>, RunnerError> {
        let executed = Start::from_argv(argv)
            .map(|start| with_env(start, env))
            .and_then(|start| self.program.execute(&start, Some(limit)));
        Ok(match executed {
            Err(sequester::Error::Interrupted) => return Err(RunnerError::Interrupted),
            Err(error) => Some(format!("the {what} could not be started: {error}")),
            Ok(execution) if execution.timed_out || execution.code != Some(0) => {
                Some(format!("the {what} {}", ended(&execution, limit)))
            }
            Ok(_) => None,
        })
    }
}

/// The request with its body's bytes: the text of `body`, or the contents of `body_file`, read
/// now. A file that cannot be read, or is larger than [`MAX_BODY_FILE`], gives the reason instead.
fn with_bytes(request: &CellRequest) -> Result<Request, String> {
    let body = match &request.body {
        None => None,
        Some(body) => Some(Body {
            content_type: body.content_type.clone(),
            bytes: match &body.source {
                BodySource::Text(text) => text.as_bytes().to_vec(),
                BodySource::File(path) => read_body_file(path)?,
            },
        }),
    };
    Ok(Request {
        method: request.method,
        url: request.url.clone(),
        body,
    })
}

/// Reads a body file, relative to the current folder, up to [`MAX_BODY_FILE`] bytes.
fn read_body_file(path: &str) -> Result<Vec<u8>, String> {
    let file = File::open(path)
        .map_err(|error| format!("the body file '{path}' could not be read: {error}"))?;
    let mut bytes = Vec::new();
    file.take(MAX_BODY_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("the body file '{path}' could not be read: {error}"))?;
    if bytes.len() as u64 > MAX_BODY_FILE {
        return Err(format!(
            "the body file '{path}' is larger than the limit of {} MiB",
            MAX_BODY_FILE / 1_048_576
        ));
    }
    Ok(bytes)
}

/// A start of the spec's command, whose standard output is discarded when the spec does not read
/// it (ADR dz8c).
pub(crate) fn for_output(spec: &Spec, start: Start) -> Start {
    if spec.reads_output() {
        start
    } else {
        start.stdout(sequester::Stdout::Discard)
    }
}

/// A start with the spec's variables (ADR yufv).
pub(crate) fn with_env(start: Start, env: &[(String, String)]) -> Start {
    env.iter()
        .fold(start, |start, (name, value)| start.env(name, value))
}

/// How a command that did not succeed ended, for a reason: its time limit, its exit code, or a signal.
pub(crate) fn ended(execution: &Execution, limit: Duration) -> String {
    if execution.timed_out {
        format!(
            "was stopped after its time limit of {}",
            describe_timeout(limit)
        )
    } else {
        match execution.code {
            Some(code) => format!("exited with code {code}"),
            None => "was killed by a signal".to_string(),
        }
    }
}

pub(crate) fn started(error: sequester::Error) -> RunnerError {
    match error {
        sequester::Error::Interrupted => RunnerError::Interrupted,
        other => RunnerError::NotStarted(other),
    }
}

pub(crate) fn to_os(words: Vec<String>) -> Vec<OsString> {
    words.into_iter().map(OsString::from).collect()
}

pub(crate) fn describe_timeout(limit: Duration) -> String {
    let millis = limit.as_millis();
    if millis.is_multiple_of(3_600_000) {
        format!("{} h", millis / 3_600_000)
    } else if millis.is_multiple_of(60_000) {
        format!("{} min", millis / 60_000)
    } else if millis.is_multiple_of(1000) {
        format!("{} s", millis / 1000)
    } else {
        format!("{millis} ms")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_limit_is_described_in_its_own_unit() {
        assert_eq!(describe_timeout(Duration::from_secs(600)), "10 min");
        assert_eq!(describe_timeout(Duration::from_secs(7200)), "2 h");
        assert_eq!(describe_timeout(Duration::from_millis(1500)), "1500 ms");
    }
}
