//! Service lifecycle management: start, readiness probing, liveness checks, and shutdown.

use std::time::{Duration, Instant};

use ledgerbook_spec::Spec;
use sequester::{wait_ready, Readiness, Service, ServiceState, Start, Stopped};

use crate::hooks::{describe_timeout, CellPlan};
use crate::{Request, Runner, RunnerError};

/// The longest a single readiness request may take, so an interruption is seen within seconds.
const READY_REQUEST_LIMIT: Duration = Duration::from_secs(2);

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

impl Runner<'_> {
    /// Starts the spec's service for the cell and waits until its `ready` URL answers 2xx.
    pub(crate) fn bring_up(&self, spec: &Spec, plan: &CellPlan) -> Result<Bring, RunnerError> {
        let (Some(service), Some(argv)) = (&spec.service, plan.service_command.as_deref()) else {
            return Ok(Bring::NoService);
        };
        let ready = Request::get(&service.ready);
        let start = Start::from_argv(argv).map_err(RunnerError::ServiceNotStarted)?;
        let since = Instant::now();
        let mut running = self
            .program
            .start(&start)
            .map_err(RunnerError::ServiceNotStarted)?;
        // Ready when the `ready` URL answers 2xx. A request waits no longer than the time left.
        let mut probe = |within: Duration| {
            matches!(
                self.http.probe(&ready, within.min(READY_REQUEST_LIMIT)),
                Ok(reply) if (200..300).contains(&reply.status)
            )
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
        Ok(match readiness {
            Readiness::Ready { after } => Bring::Up(Up {
                service: running,
                ready_after: after,
            }),
            Readiness::Exited { code } => Bring::Down {
                reason: match code {
                    Some(code) => {
                        format!("the service exited with code {code} before it was ready")
                    }
                    None => "the service was killed before it was ready".to_string(),
                },
                service: running,
            },
            Readiness::NotReady => Bring::Down {
                reason: format!(
                    "the service was not ready after {}",
                    describe_timeout(service.ready_timeout)
                ),
                service: running,
            },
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
            let reason = match code {
                Some(code) => format!("the service exited with code {code} while running"),
                None => "the service was killed while running".to_string(),
            };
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
