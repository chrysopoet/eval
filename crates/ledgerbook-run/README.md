# ledgerbook-run

The command adapter and the process port. It starts programs, and reads the run a measurement command prints. It depends on [`ledgerbook`](../ledgerbook/README.md) and [`ledgerbook-json`](../ledgerbook-json/README.md). It is the only component that starts processes, and the only one with `unsafe` code ([ADR 0005](../../docs/adr/0005-command-adapter.md), [ADR 0008](../../docs/adr/0008-services.md), [ADR 0015](../../docs/adr/0015-service-memory-requests-and-predictions.md), [ADR 0017](../../docs/adr/0017-service-footprint-and-request-body-file.md)).

## The port

`Program` is what the runner needs from the machine. `System` is its implementation; tests use a fake that can fail on demand.

| Method | Does |
|---|---|
| `execute(argv, limit)` | Starts a program, waits for it for at most `limit`, and returns its standard output, exit code, time, peak memory, and whether the limit was reached |
| `start_service(argv)` | Starts a program that keeps running, and returns a `Service` that says whether it is still running (`state`). `stop` stops it and returns `Stopped`, with its peak memory and, on macOS, its peak footprint; dropping it stops it too |

`measure(program, argv, time)` runs a command and reads the run it printed, in the form of [`ledgerbook-json`](../ledgerbook-json/README.md). It adds the program, never its arguments, as the condition `command`, because an argument may hold a secret ([ADR 0009](../../docs/adr/0009-secrets-and-private-data.md)).

## What `System` does

- **No shell, no input.** The program is started directly with its arguments, with empty standard input. Its standard error goes to ours.
- **Output goes to a temporary file,** not a pipe. A process left holding it cannot hold the caller.
- **Every program has its own process group** (a job object on Windows). When a program ends, what it left running is stopped. A time limit or an interruption stops the whole group.
- **A time limit** stops the program and reports it. It is never a wait without end.
- **An interruption:** `System::new(flag)` takes a flag that the caller sets on Ctrl-C. The wait ends, the group is stopped, and the call returns an error of kind `Interrupted`.
- **Peak memory** is the largest resident memory of the program, a command's or a service's own process: Unix reads it from `wait4`, Windows from `GetProcessMemoryInfo` on the process handle. A service's is read when it is stopped, or when it has ended by itself; a process it started is not counted.
- **Peak footprint,** on macOS only, is the kernel's lifetime peak of the physical footprint of a service's own process (`ri_lifetime_max_phys_footprint`, as `/usr/bin/time -l` reports it), which counts the GPU memory it held. When the service has ended, `waitid` with `WNOWAIT` sees it without reaping it, `proc_pid_rusage` reads the footprint, and `wait4` then reaps it, so the figure covers its whole life. On Linux and Windows it is `None`.
- **Stopping a service:** Unix sends SIGTERM to the group; when its first process has ended, or after 5 seconds, what remains gets SIGKILL. Windows ends the job at once.

## Test

Unit tests use the fake. Tests of the real processes run small commands through the shell. The tests of process groups, services, a service's peak memory, escalation to SIGKILL and interruption run on Unix only, and the test that a service holding 100 MiB reports at least that footprint on macOS only; the Windows code is tested only by the Windows CI job.
