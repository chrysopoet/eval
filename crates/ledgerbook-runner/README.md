# ledgerbook-runner

The runner: it runs every cell of a [spec](../ledgerbook-spec/README.md), reads the run each command prints, and records it. It depends on [`ledgerbook`](../ledgerbook/README.md), [`ledgerbook-json`](../ledgerbook-json/README.md), [`ledgerbook-run`](../ledgerbook-run/README.md) and [`ledgerbook-spec`](../ledgerbook-spec/README.md), and on no process, network or storage technology ([ADR 0006](../../docs/adr/0006-spec-and-runner.md)).

## What a run does

For each cell, in grid order: the warm-up runs (nothing is recorded), then the recorded runs. Each recorded run is stored as soon as it ends, so an interruption keeps the runs before it.

A run fails when the command exits with a code other than 0, is stopped at its time limit, prints something that is not a run, or uses an observation name the runner records. A run that fails is recorded too, with `passed` false.

## Observations

`ledgerbook schema` lists, under `observations`, what the runner records with every run: each name, its unit and when it is recorded. The list is the table `RECORDED`, and a test keeps it equal to what a run records ([ADR 0006](../../docs/adr/0006-spec-and-runner.md), [ADR 0007](../../docs/adr/0007-observers.md), [ADR 0008](../../docs/adr/0008-services.md)).

The run's own observations come first. They may not use these names. `passed` is false, and the run is recorded all the same, when the command fails.

## Conditions

In order of precedence: the command's output, the machine's, the spec's and the grid's, then `command`, `service`, `spec_sha256` and `spec_version`, which the runner sets. `command` and `service` are the spec's commands as written, with the grid values filled in.

## Services

With a `[service]` the runner starts it, polls its `ready` URL until it answers 2xx, runs the command while it is up, requests `http`, and stops it ([ADR 0008](../../docs/adr/0008-services.md)). With `lifetime = "cell"` this is once per cell, with `"run"` around every run. The service is stopped on every way out of a cell, because dropping it stops it.

- **It exits, or is not ready in time:** the runs it was for are recorded as not passed, with only `passed`, and the spec goes on to the next cell.
- **Its program cannot be started:** the spec stops, and the runs before it stay.

## Use as a library

The runner is composed by the program that uses it: it takes the ports, the clock, the machine's conditions and the spec's hash. The working example, with the real adapters, is in [`ledgerbook-consumer`](../ledgerbook-consumer/README.md), and the command builds the same thing in `spec run`.

## Ports

| Port | Is | Implemented by |
|---|---|---|
| `Program` | Starting programs and services | [`ledgerbook-run`](../ledgerbook-run/README.md) |
| `HttpClient` | One timed GET request. Defined here | [`ledgerbook-http`](../ledgerbook-http/README.md) |
| `RunStore` | Storing runs | [`ledgerbook-sqlite`](../ledgerbook-sqlite/README.md) |

The caller also passes the clock, the machine's conditions, the spec's hash, how long to wait between readiness requests, and a function that says whether the user interrupted.

## Test

Tests use fakes for all three ports. The fake program logs starts, runs and stops in order, so the tests check when a service is started and stopped. No test starts a process or opens a socket.
