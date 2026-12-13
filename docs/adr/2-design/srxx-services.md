+++
id = "srxx"
title = "Services: run alongside a measured command"
date = 2026-12-03
needs = ["dz8c", "um53", "23x5"]
amends = ["dz8c", "um53", "23x5"]
supersedes = []

[[claims]]
id = "c1"
text = "A run-lifetime service is started and stopped around every run"
check = "test crates/ledgerbook-runner/src/lib.rs::a_run_lifetime_starts_and_stops_a_service_around_every_run"

[[claims]]
id = "c2"
text = "The runner waits until the ready URL answers 2xx before the command runs"
check = "test crates/ledgerbook-runner/src/lib.rs::the_runner_waits_until_the_ready_url_answers"

[[claims]]
id = "c3"
text = "A service that never becomes ready makes its runs not passed, without running the command"
check = "test crates/ledgerbook-runner/src/lib.rs::a_service_that_is_never_ready_makes_not_passed_runs_without_running_the_command"

[[claims]]
id = "c4"
text = "Ctrl-C stops the command and the service and exits 130"
check = "test crates/ledgerbook-cli/tests/cli.rs::ctrl_c_stops_the_command_and_the_service_and_exits_130"
+++
# ADR srxx: Services: run alongside a measured command

## Context

[ADR 23x5](23x5-observers.md) lets a spec name an `http` URL that the runner requests after each passing command, and says a command that starts a service must leave it running. That has two faults, found after it was built:

- **A hang.** The runner reads the command's standard output through a pipe until the pipe closes. A service left running by the command inherits the pipe, so the read does not end when the command exits, and the time limit does not cover it. A spec can wait for as long as the service lives. A test shows it: a command that exits after starting a 6 second background process made the runner wait 6 seconds.
- **No way to stop the service.** The runner only kills a command at its time limit, and only that one process. A service started by the command runs on after the spec, and the next run starts another.

Decided with the user on 2026-12-03: fix the hang, and let the runner manage the service.

## Decision

### Output goes to a file, not a pipe (the hang)

A command's standard output is written to an anonymous temporary file, not read through a pipe. When the command exits, the runner reads the file. A process that is still running and holds the file open cannot hold the runner. This applies to `ledgerbook run` and to specs, with or without a time limit.

### Every process ends with its run

Each program the runner starts, the command and the service, is started in its own process group (Unix) or in a job object that ends its processes when it closes (Windows).
- When the command exits, anything it left running is stopped. A command cannot leave a process behind. This replaces the rule in ADR 23x5 that a service must outlive the command; a service is now named in the spec.
- When a command is stopped at its time limit, its whole group is stopped, not only the first process.

### The service

A spec may have a `[service]` table:

```toml
[service]
command = ["./server", "--model", "{model}"]    # argv, no shell; placeholders as in `command`
ready = "http://127.0.0.1:8080/health"          # polled with GET until it answers 2xx
ready_timeout = "5m"                            # required; how long the service may take to be ready
lifetime = "cell"                               # "cell" (default) or "run"
```

- **Start.** The runner starts the service, then polls `ready` every 100 ms until a 2xx answer, an exit of the service, or `ready_timeout`.
- **Lifetime.** With `cell`, one service serves a cell's warm-up and recorded runs, and is stopped after the cell. With `run`, a service is started and stopped around every run, warm-up runs included.
- **The measured command and the `http` request run while the service is up.** `http` is requested after each passing command, and the service is stopped after that.
- **Stop.** On Unix the group gets SIGTERM. When its first process has ended, or after 5 seconds, whatever remains gets SIGKILL. The runner waits for this to finish before it goes on, so a service on a fixed port is gone before the next cell starts its own. On Windows the job is terminated at once. A service is also stopped when the spec ends in any way: an error, a panic, or Ctrl-C.
- **The service stays in the foreground.** A service that detaches itself ends its first process at once. The runner then sees it as exited before it was ready.
- **Its output.** Standard output is discarded. Standard error goes to ledgerbook's standard error, so a service that fails can be read. Standard input is empty.
- **Placeholders** in the service `command` name grid parameters, as in `command`. The URLs are literal.
- **Recorded:** each run has the condition `service` (the command line), and, with `lifetime = "run"`, the observation `service_ready` (ms, lower is better): the time from starting the service until it answered. A `cell` service has no such observation, since its start belongs to no single run.

### When the service does not come up

- **The program cannot be started** (not installed, not executable): the spec stops with exit 1, `service_not_started`. Runs recorded before it stay. This is a mistake in the spec or the machine, as for a command.
- **It exits before it is ready, or is not ready in time:** the runs it was for are recorded as not passed, with only `passed` (false), since no command ran. The reason goes to standard error. The spec goes on to the next cell. A model that cannot load is a result.

### Interruption

Ctrl-C and SIGTERM stop the run cleanly. The process port checks for an interruption while it waits. On one it stops the command's group and returns an interruption; the runner stops the service and returns; the CLI exits 130 with the error `interrupted`. Runs already recorded stay. `ledgerbook run` and `spec run` handle it; the other commands do not need to.

### The port

`Program` gains `start_service`. It returns a `Service` that reports whether it is still running, and that stops the service when it is dropped, so no code path can forget to stop it. `Program::execute` returns an interruption as an error of kind `Interrupted`. The system adapter implements both; tests use a fake that records starts, runs and stops in order.

### Crates

No new crate. The process groups, the service and the interruption are in `ledgerbook-run`; the lifetime and readiness logic is in `ledgerbook-runner`; the format is in `ledgerbook-spec`. `ledgerbook-run` gains `tempfile`; the CLI gains `ctrlc`.

### Errors

- `service_not_started` (exit 1): the service program could not be started.
- `interrupted` (exit 130): Ctrl-C or SIGTERM. For `run` and `spec run`.
- `spec_invalid` (exit 2): a malformed `[service]`, as for any field.

## Consequences

**Positive**
- A spec can measure a server: start it, wait until it is ready, run a command against it, stop it.
- The hang is gone, with or without a time limit.
- No run leaves a process behind, including on Ctrl-C.
- Cold-load time is a recorded observation.

**Negative**
- Processes are managed per platform, with unsafe calls on Windows and Unix, in the process adapter only.
- A process that is killed outright (SIGKILL of ledgerbook itself) cannot clean up. Its service keeps running.
- A command that deliberately starts a daemon for later use is stopped with its run. It must be a `[service]` instead.
- The Windows code (job objects, `GetProcessMemoryInfo`) is compiled and tested only by the Windows CI job. The Unix tests for process groups, services and interruption have no Windows twin yet.

## Alternatives considered

- **Time-limit the output read, and keep a pipe.** Fixes the hang for a spec but not for `ledgerbook run`, which has no limit, and a limit that ends a command that has already exited is the wrong outcome. Rejected.
- **A service per spec.** Cheaper, but a cell cannot be measured cold, and the grid cannot change the service. Rejected; `lifetime` covers cell and run.
- **Record a failed service as a spec error.** Simpler, but a grid where one model does not load would stop before the other cells. Rejected: it is a result.
- **A shell string for the service.** Rejected as for the command.
