# ledgerbook-run

The command adapter. It runs a measurement command and reads the run the command prints. It depends on [`ledgerbook`](../ledgerbook/README.md), [`ledgerbook-json`](../ledgerbook-json/README.md) and the core of [sequester](https://github.com/chrysopoet/sequester), another product, whose `Program` port starts, waits for and stops programs ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-command-adapter.md), [ADR h4c4](../../docs/adr/2026-12-04-153039-h4c4-processes-through-ampoule.md), [ADR xdnu](../../docs/adr/2026-12-07-215933-xdnu-processes-through-sequester.md)). It starts no process itself.

## Interface

| Item | Does |
|---|---|
| `measure(program, argv, time)` | Runs a command through a `Program` and reads the run it printed, in the form of [`ledgerbook-json`](../ledgerbook-json/README.md). It adds the program, never its arguments, as the condition `command`, because an argument may hold a secret ([ADR t8dy](../../docs/adr/2026-12-03-153149-t8dy-secrets-and-private-data.md)) |
| `read_run(stdout, time)` | Reads a run from a command's standard output, which must be UTF-8 text |
| `machine_conditions()` | The conditions every run has: `os`, `arch` and `ledgerbook_version` |
| `machine_details(program)` | More of the machine, where the system offers it ([ADR yufv](../../docs/adr/2026-12-06-150927-yufv-a-measurement-workflow-without-wrappers.md)): `cpu`, `cpus`, `memory_bytes`, `os_version`; from `sysctl` and `sw_vers` through `program` on macOS, from `/proc` and `/etc/os-release` on Linux. A failure leaves a condition out |
| `command_line(argv)` | A command as it would be typed, for the condition a spec records |
| `MeasureError` | No command, not started (with sequester's reason), failed, output that is not a run, interrupted |
| `LineReader` | Splits a command's output into lines as it comes, in pieces of any size, within a limit on lines and on the bytes of one; hands each non-empty line with its number ([ADR jmnq](../../docs/adr/2026-12-07-212037-jmnq-many-runs-from-one-command-and-a-comparison-of-pass-rates.md)) |
| `LineLimit` | Which limit stopped the reading: too many lines, or a line too long (with its number) |

The adapter of the port that starts real processes is sequester's `sequester-process`, which the command and [`ledgerbook-consumer`](../ledgerbook-consumer/README.md) compose.

## Test

Unit tests use a fake `Program`. Property and fuzz tests (`tests/properties.rs`) check the line reader: any bytes, cut anywhere, never panic it; each line is handed once and whole; and its limits hold. A few tests run real commands through `sequester-process`: a run is read, a failure, a missing program, and an interruption (Unix). The tests of processes themselves are sequester's.
