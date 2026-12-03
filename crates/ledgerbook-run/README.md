# ledgerbook-run

The command adapter and the process port. It starts programs, and reads the run a measurement command prints. It depends on [`ledgerbook`](../ledgerbook/README.md) and [`ledgerbook-json`](../ledgerbook-json/README.md). It is the only component that starts processes, and the only one with `unsafe` code ([ADR 0005](../../docs/adr/0005-command-adapter.md), [ADR 0008](../../docs/adr/0008-services.md)).

## The port

`Program` is what the runner needs from the machine. `System` is its implementation; tests use a fake that can fail on demand.

| Method | Does |
|---|---|
| `execute(argv, limit)` | Starts a program, waits for it for at most `limit`, and returns its standard output, exit code, time, peak memory, and whether the limit was reached |
| `start_service(argv)` | Starts a program that keeps running, and returns a `Service` that says whether it is still running. Dropping it stops the service |

`measure(program, argv, time)` runs a command and reads the run it printed, in the form of [`ledgerbook-json`](../ledgerbook-json/README.md). It adds the program, never its arguments, as the condition `command`, because an argument may hold a secret ([ADR 0009](../../docs/adr/0009-secrets-and-private-data.md)).

## What `System` does

- **No shell, no input.** The program is started directly with its arguments, with empty standard input. Its standard error goes to ours.
- **Output goes to a temporary file,** not a pipe. A process left holding it cannot hold the caller.
- **Every program has its own process group** (a job object on Windows). When a program ends, what it left running is stopped. A time limit or an interruption stops the whole group.
- **A time limit** stops the program and reports it. It is never a wait without end.
- **An interruption:** `System::new(flag)` takes a flag that the caller sets on Ctrl-C. The wait ends, the group is stopped, and the call returns an error of kind `Interrupted`.
- **Peak memory** is the largest resident memory of the program: Unix reads it from `wait4`, Windows from `GetProcessMemoryInfo`.
- **Stopping a service:** Unix sends SIGTERM to the group; when its first process has ended, or after 5 seconds, what remains gets SIGKILL. Windows ends the job at once.

## Test

Unit tests use the fake. Tests of the real processes run small commands through the shell. The tests of process groups, services, escalation to SIGKILL and interruption run on Unix only; the Windows code is tested only by the Windows CI job.
