//! Service lifecycle management: start, readiness probing, liveness checks, and shutdown.

use std::time::{Duration, Instant};

use ledgerbook_spec::Spec;
use sequester::{wait_ready, Readiness, Service, ServiceState, Start, Stopped};

use crate::hooks::{describe_timeout, CellPlan};
use crate::{Request, Runner, RunnerError};

/// The longest a single readiness request may take, so an interruption is seen within seconds.
const READY_REQUEST_LIMIT: Duration = Duration::from_secs(2);
/// Maximum number of trailing stderr bytes included in service diagnostics.
const MAX_STDERR_TAIL_BYTES: usize = 512;

/// A service that is still running: it answered, or it did not and is held only to be stopped.
pub(crate) struct Up {
    pub(crate) service: Box<dyn Service>,
    pub(crate) ready_after: Duration,
}

/// What came of starting the service of a cell or a run.
pub(crate) enum Bring {
    NoService,
    Up(Up),
    /// It exited, or was not ready in time. The reason is for people. The service is held so that
    /// stopping it reads its memory.
    Down {
        reason: String,
        service: Box<dyn Service>,
    },
}

/// Formats a bounded single-line tail of captured service stderr for diagnostics.
fn format_stderr_tail(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let slice = if bytes.len() > MAX_STDERR_TAIL_BYTES {
        let mut start = bytes.len() - MAX_STDERR_TAIL_BYTES;
        while start < bytes.len() && (bytes[start] & 0xC0) == 0x80 {
            start += 1;
        }
        &bytes[start..]
    } else {
        bytes
    };
    let text = String::from_utf8_lossy(slice);
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    if bytes.len() > MAX_STDERR_TAIL_BYTES {
        Some(format!("…{collapsed}"))
    } else {
        Some(collapsed)
    }
}

fn append_diagnostics(
    mut reason: String,
    last_probe: Option<&str>,
    stderr: Option<&str>,
) -> String {
    if let Some(probe) = last_probe {
        reason.push_str(&format!("; last readiness probe: {probe}"));
    }
    if let Some(tail) = stderr {
        reason.push_str(&format!("; service stderr: {tail}"));
    }
    reason
}

impl Runner<'_> {
    /// Starts the spec's service for the cell and waits until its `ready` URL answers 2xx.
    pub(crate) fn bring_up(
        &self,
        spec: &Spec,
        plan: &CellPlan,
        label: &str,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Bring, RunnerError> {
        let (Some(service), Some(argv)) = (&spec.service, plan.service_command.as_deref()) else {
            return Ok(Bring::NoService);
        };
        progress(&format!("{label}: starting service"));
        let ready = Request::get(&service.ready);
        let start = Start::from_argv(argv)
            .map(|start| start.stderr(sequester::Stderr::Tail))
            .map_err(RunnerError::ServiceNotStarted)?;
        let since = Instant::now();
        let mut running = self
            .program
            .start(&start)
            .map_err(RunnerError::ServiceNotStarted)?;
        let mut last_probe: Option<String> = None;
        // Ready when the `ready` URL answers 2xx. A request waits no longer than the time left.
        let mut probe =
            |within: Duration| match self.http.probe(&ready, within.min(READY_REQUEST_LIMIT)) {
                Ok(reply) if (200..300).contains(&reply.status) => true,
                Ok(reply) => {
                    last_probe = Some(format!("HTTP {}", reply.status));
                    false
                }
                Err(error) => {
                    last_probe = Some(error.to_string());
                    false
                }
            };
        let readiness = wait_ready(
            running.as_mut(),
            &mut probe,
            since,
            service.ready_timeout,
            self.poll,
            self.interrupted,
        )
        .map_err(|error| match error {
            sequester::Error::Interrupted => RunnerError::Interrupted,
            other => RunnerError::ServiceNotStarted(other),
        })?;
        drop(probe);
        Ok(match readiness {
            Readiness::Ready { after } => {
                progress(&format!(
                    "{label}: service ready in {} ms",
                    after.as_millis()
                ));
                Bring::Up(Up {
                    service: running,
                    ready_after: after,
                })
            }
            Readiness::Exited { code } => {
                let stderr_tail = running
                    .tail()
                    .ok()
                    .and_then(|bytes| format_stderr_tail(&bytes));
                let base = match code {
                    Some(code) => {
                        format!("the service exited with code {code} before it was ready")
                    }
                    None => "the service was killed before it was ready".to_string(),
                };
                let reason =
                    append_diagnostics(base, last_probe.as_deref(), stderr_tail.as_deref());
                progress(&format!("{label}: {reason}"));
                Bring::Down {
                    reason,
                    service: running,
                }
            }
            Readiness::NotReady => {
                let stderr_tail = running
                    .tail()
                    .ok()
                    .and_then(|bytes| format_stderr_tail(&bytes));
                let base = format!(
                    "the service was not ready after {}",
                    describe_timeout(service.ready_timeout)
                );
                let reason =
                    append_diagnostics(base, last_probe.as_deref(), stderr_tail.as_deref());
                progress(&format!("{label}: {reason}"));
                Bring::Down {
                    reason,
                    service: running,
                }
            }
        })
    }
}

/// Checks whether a cell-lifetime service is still running; if it has exited, transitions it into
/// `Bring::Down` so subsequent warm-ups and repeats do not run against a dead service.
pub(crate) fn check_cell_service(service: &mut Option<Bring>) -> Result<(), RunnerError> {
    let Some(Bring::Up(up)) = service.as_mut() else {
        return Ok(());
    };
    match up.service.state().map_err(RunnerError::ServiceNotStarted)? {
        ServiceState::Running => Ok(()),
        ServiceState::Exited(code) => {
            let stderr_tail = up
                .service
                .tail()
                .ok()
                .and_then(|bytes| format_stderr_tail(&bytes));
            let base = match code {
                Some(code) => format!("the service exited with code {code} while running"),
                None => "the service was killed while running".to_string(),
            };
            let reason = append_diagnostics(base, None, stderr_tail.as_deref());
            if let Some(Bring::Up(up)) = service.take() {
                *service = Some(Bring::Down {
                    reason,
                    service: up.service,
                });
            }
            Ok(())
        }
    }
}

/// Stops a service and gives what it used.
pub(crate) fn stop(service: &mut dyn Service) -> Result<Stopped, RunnerError> {
    service.stop().map_err(RunnerError::ServiceNotStarted)
}
