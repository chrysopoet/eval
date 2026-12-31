# poet-eval-run

The command adapter. It runs a measurement command and reads the run the command prints. It depends on [`poet-eval`](../poet-eval/README.md), [`poet-eval-json`](../poet-eval-json/README.md) and the core of [poet-proc](https://github.com/chrysopoet/proc), another product, whose `Program` port starts, waits for and stops programs ([spec-and-runner](../../docs/adr/spec-and-runner.md), [observers-and-services](../../docs/adr/observers-and-services.md)). It starts no process itself.

## Interface

| Item | Does |
|---|---|
| `measure(program, argv, time)` | Runs a command through a `Program` and reads the run it printed, in the form of [`poet-eval-json`](../poet-eval-json/README.md). It adds the program, never its arguments, as the condition `command`, because an argument may hold a secret ([store-and-workspaces](../../docs/adr/store-and-workspaces.md)) |
| `read_run(stdout, time)` | Reads a run from a command's standard output, which must be UTF-8 text |
| `machine_conditions()` | The conditions every run has: `os`, `arch` and `poet_eval_version` |
| `machine_details(program)` | More of the machine, where the system offers it ([measurement-workflow](../../docs/adr/measurement-workflow.md)): `cpu`, `cpus`, `memory_bytes`, `os_version`; from `sysctl` and `sw_vers` through `program` on macOS, from `/proc` and `/etc/os-release` on Linux. A failure leaves a condition out |
| `command_line(argv)` | A command as it would be typed, for the condition a spec records |
| `MeasureError` | No command, not started (with poet-proc's reason), failed, output that is not a run, interrupted |
| `LineReader` | Splits a command's output into lines as it comes, in pieces of any size, within a limit on lines and on the bytes of one; hands each non-empty line with its number ([spec-and-runner](../../docs/adr/spec-and-runner.md)) |
| `LineLimit` | Which limit stopped the reading: too many lines, or a line too long (with its number) |

The adapter of the port that starts real processes is poet-proc's `poet-proc-process`, which the command and [`poet-eval-consumer`](../poet-eval-consumer/README.md) compose.

## Test

Unit tests use a fake `Program`. Property and fuzz tests (`tests/properties.rs`) check the line reader: any bytes, cut anywhere, never panic it; each line is handed once and whole; and its limits hold. A few tests run real commands through `poet-proc-process`: a run is read, a failure, a missing program, and an interruption (Unix). The tests of processes themselves are poet-proc's.
