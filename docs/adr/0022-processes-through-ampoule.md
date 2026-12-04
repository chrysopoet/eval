---
number: 0022
title: "Programs are started through ampoule: ledgerbook keeps no process code"
type: piece
status: Proposed
date: 2026-12-04
amends: [0005, 0006, 0008]
needs: [0005, 0006, 0008, 0021]
---
# ADR 0022: Programs are started through ampoule: ledgerbook keeps no process code

## Context

[ADR 0021](0021-the-runner-stays-in-ledgerbook.md) decided that process supervision lives in the core of [ampoule](https://github.com/chrysopoet/ampoule), another product, and that ledgerbook depends on that core and never on a sandbox. ampoule's ADR 0001 moves ledgerbook's process code there, and says ledgerbook switches over and deletes its own in the same change.

Until now `ledgerbook-run` held the `Program` port and its system adapter ([ADR 0005](0005-command-adapter.md), [ADR 0006](0006-spec-and-runner.md), [ADR 0008](0008-services.md)): process groups and job objects, peak memory and the macOS footprint, the escalation of a stop, interruption, and output to a file. The runner waited for a service's `ready` URL in a loop of its own.

## Decision

- **The `Program` port is ampoule's.** `ledgerbook-run` and `ledgerbook-runner` use the port, its types and its errors from the `ampoule` crate. The system adapter is ampoule's `ampoule-process`, which the command and `ledgerbook-consumer` compose. `ledgerbook-run` has no `unsafe` code left.
- **The runner waits for a service with ampoule's `wait_ready`.** Its probe is a GET of the spec's `ready` URL that answers 2xx, each request limited to the time left and to 2 seconds, as before. The order of the checks, the poll interval and the outcomes are those of ADR 0008.
- **What only ledgerbook needs stays in `ledgerbook-run`:** `measure`, reading a run from a command's output, the machine's conditions, the command line a spec records, and `MeasureError`.
- **Errors carry ampoule's.** `MeasureError::NotStarted`, `RunnerError::NotStarted` and `RunnerError::ServiceNotStarted` hold an `ampoule::Error`, and an interruption is matched by its variant, not by an error kind. The command's error codes and exit codes do not change.
- **The behaviour does not change.** A command's standard output goes to a file and is read when it ends; its standard error and a service's go to ledgerbook's; a service's standard output is discarded; a stop gives 5 seconds before SIGKILL.
- **Dependencies.** `ledgerbook-run` and `ledgerbook-runner` depend on `ampoule`; the command depends on `ampoule` and `ampoule-process`. They are path dependencies while both products are developed side by side, as for workroom ([ADR 0012](0012-workspaces-from-workroom.md)), and the dependency test of the command lists them.

## Consequences

**Positive**
- The process code, with its platform calls and `unsafe`, is written and tested once, in ampoule, for every product that starts programs.
- The readiness loop is ampoule's, so it is not written again by the next product that starts a server.
- A process failure is matched by its identity, not by an `io::ErrorKind`.

**Negative**
- ledgerbook depends on a second product, which must be public before ledgerbook is.
- `crosscheck` must reach ampoule's repository, as it reaches workroom's.

## Alternatives considered

- **Keep a copy of the process code in ledgerbook.** Rejected by ADR 0021: two copies drift.
- **Keep ledgerbook's own readiness loop.** It would be a second implementation of `wait_ready`. Rejected.
- **Convert ampoule's errors to `io::Error` at the edge.** Fewer changes, but the identity of an error would be lost again. Rejected.
