---
number: 0032
title: "A command whose output is not read: output = \"none\""
type: piece
status: Approved
date: 2026-12-09
amends: [0030]
needs: [0006, 0025, 0030]
---
# ADR 0032: A command whose output is not read: output = "none"

Approved by the owner on 2026-12-09.

## Context

A spec reads its command's standard output in one of two ways. Without `[[observe]]`, the output must be a run ([ADR 0006](0006-spec-and-runner.md)); with `[[observe]]`, it is any JSON document the entries read ([ADR 0025](0025-observations-read-from-a-commands-json.md)). [ADR 0030](0030-many-runs-from-one-command-and-a-comparison-of-pass-rates.md) added `output = "lines"`, for many of either.

Some measurements need neither. They need only what the runner records itself: how long the command took (`wall_time`), its peak memory (`peak_memory`) and whether it passed. On 2026-12-09, another product's measurement compared the start of two sandboxes. One ran `true` in a microVM, and the other ran a small program in a process VM. Neither command prints a run. All 20 runs were recorded as not passed ("its output is not a run"), although each command exited 0 and its time and memory were measured. The only ways around it were a shell wrapper that prints a run, which adds a shell's start to every run, or a tool of one's own that prints one. ledgerbook has the time and the memory, and cannot keep them as a pass.

hyperfine, the common tool for timing a command, never reads the command's output: it times the command and discards its output by default (from its README, not run here).

## Decision

- **A spec may set `output = "none"`.** The command's standard output is not read; it is discarded as it comes, so a command that prints a great deal holds no memory.
- **A run passes** when the command exits 0 within its time limit. It holds what the runner records: `wall_time`, `peak_memory` and `passed`, with copies their combined forms ([ADR 0024](0024-concurrent-copies.md)), and the timings of an `http` request when the spec has one.
- **A run that does not pass** gives its reason as today: its exit code, its time limit or a signal.
- **`spec check` refuses `"none"` with `[[observe]]`** (`spec_invalid`, naming both): the entries would read an output that is not read. Copies, a service, `http` and a `[[prediction]]` of a recorded observation are allowed, as with `"one"`.
- **`schema` describes the value,** and `spec check`'s text says the runs record only what the runner measures.
- **The rule is the library's.** `ledgerbook-spec` reads the value and `ledgerbook-runner` skips reading the output, so a product that uses the libraries gets the same runs.

### How it is checked

- **Unit:** the spec reads `"none"`; it is refused with `[[observe]]`.
- **Integration, in the runner, with the fake supervisor:** a command that prints nothing passes with `wall_time` and `peak_memory` and no other observation; a command that prints text that is not JSON passes too; one that exits 1 does not pass, with its exit code as the reason.
- **Consumer:** a spec with `output = "none"` run through the libraries records a run that passed.
- **Snapshot:** the `schema` document, updated.

## Consequences

**Positive**
- A command is timed as it is, with no wrapper and no shell.
- The runs of such a measurement pass, so `summary` and `compare` read them.

**Negative**
- A third value of `output` to document and keep.
- A command that does print a run, given `"none"` by mistake, loses its observations without an error; `spec check` says what the runs record.

## Alternatives considered

- **Treat an empty output as a run with no observations,** under `"one"`. No new value, but a command that should print a run and prints nothing would pass silently. Rejected: it hides a failure.
- **A shell wrapper that prints a run,** in the spec. No change to ledgerbook, but every run pays a shell's start, and the workaround is repeated in every spec. Rejected.
- **The name `"ignored"`.** It says the same, but the other values (`"one"`, `"lines"`) name what the output holds. Rejected for `"none"`.

## Open questions

None.
