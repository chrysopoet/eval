---
number: 0025
title: "Observations read from a command's JSON: a spec names the fields of any JSON output to record"
type: piece
status: Approved
date: 2026-12-06
amends: [0006, 0024]
needs: [0006, 0024]
---
# ADR 0025: Observations read from a command's JSON: a spec names the fields of any JSON output to record

## Context

A spec's command must print a run in ledgerbook's format ([ADR 0006](0006-spec-and-runner.md)). Many tools already print JSON of their own: a sandbox's result, a benchmark tool's report, any command with `--json`. Measuring one today needs a wrapper script per tool that runs it and rewrites its output as a run. Each wrapper is code to keep and test, and it copies the tool's field names into a second place, where a renamed field goes unnoticed until someone reads the numbers.

## Decision

- **A spec may have `[[observe]]` entries.** Each has:
  - `name`: the observation recorded; a valid name, unique, and neither an observation the runner records nor a prediction's name.
  - `pointer`: a JSON Pointer ([RFC 6901](https://www.rfc-editor.org/rfc/rfc6901)) into the command's standard output. Placeholders are not allowed: what a field is called does not change from cell to cell.
  - `unit` and `better` (`lower`, `higher` or `none`, default `none`): required for a number, refused for a flag or text.
  - `kind`: `number`, `flag` or `text`, default `number`.
- **With `[[observe]]`, the output is read as any JSON document,** not as a run. Each entry records one observation of its kind: a JSON number as a number, `true` or `false` as a flag, a string as text.
- **A run passes** only when the command exits 0 in time, its output is JSON, and every pointer finds a value of its entry's kind. Otherwise the run is recorded as not passed, as ADR 0006 records a failed run, and the reason names each pointer that found nothing or found another kind. A field that a tool renamed is a failure, never a gap.
- **`spec check` refuses an invalid entry** with `spec_invalid`, the detail naming the entry: a pointer that is not valid RFC 6901, a duplicate or reserved name, a unit or direction on a flag or text, a number without a unit.
- **With concurrent copies ([ADR 0024](0024-concurrent-copies.md)),** each copy's output is read the same way, and a copy passes as a run passes above. The numbers the copies give are combined into `NAME_median`, `NAME_max` and `NAME_sum` as ADR 0024 says.
- **`schema` describes `[[observe]]`** in the spec, and `ledgerbook-spec` reads it, so a product that uses the libraries reads the same entries. The pointer lookup is in `ledgerbook-spec`, which already depends on the JSON library; no dependency is added.
- **Without `[[observe]]`,** nothing changes: the command prints a run.

## Consequences

**Positive**
- A tool with JSON output is measured with a spec alone: no wrapper to write, keep or test.
- The tool's field names are in one place, the spec, and a change to them fails the run that reads them.

**Negative**
- A spec now depends on the shape of another program's output. That shape is the program's interface, versioned with it; the spec records the program's version only if the program prints it and a pointer reads it.
- A command that prints both a run and other JSON must choose one form per spec.

## Alternatives considered

- **A wrapper script per tool.** Rejected: one script per tool to keep and test, and the tool's names copied into it.
- **A query language** (jq, JSONPath). Rejected for now: a pointer names one field exactly, which is all a measurement needs, and a query language would add a dependency and a second way to fail. A computed value is the measured program's to print.
- **Both a run and `[[observe]]` from the same output.** Rejected: two ways to read one output, and a run's own observations could clash with the entries.

## Open questions

- None for this piece.
