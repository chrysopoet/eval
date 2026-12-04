---
number: 0018
title: "Summary and compare read the runs that passed"
type: decision
status: Proposed
date: 2026-12-04
amends: [0006]
needs: [0006, 0014]
---
# ADR 0018: Summary and compare read the runs that passed

## Context

A spec records a run that fails, with `passed` false, so that a pass rate can be measured ([ADR 0006](0006-spec-and-runner.md)). A failed run keeps what was measured before it failed: its wall time, the peak memory of its command or service, and, since [ADR 0015](0015-service-memory-requests-and-predictions.md), the predictions paired with them.

`summary` and `compare` read every run of a group. A failed run therefore skews every observation of its group, not only `passed`. Seen on 2026-12-04, when a spec whose request body file was missing failed three runs: the service had loaded its model and read no prompt, its peak memory was recorded and paired with the prediction, and the group showed six runs and a median error of 42% instead of 22%. `summary` has no way to leave them out: `--condition` matches conditions, and `passed` is an observation.

## Decision

- **A run counts as failed** when it has the observation `passed` and it is false. A run with no `passed` observation, such as one made by `record` or `run`, has no notion of failing and always counts.
- **`summary` and `compare` read only the runs that did not fail,** for every observation but `passed`. The observation `passed` is read over every run, since counting failures is its purpose.
- **`--include-failed`** on `summary` and `compare` reads every run, as they do today.
- **What is left out is shown.** Each group of `summary`, and each side of `compare`, gives `not_passed`: how many of its runs were left out, always present, 0 when none. A group whose every run failed is still listed, with no figures, so it is not missing without a reason.
- **`runs` stays the number of runs in the group,** failed ones included; the figures count the values of the runs read.
- **The library owns the rule.** `summarise` and `compare_groups` take which runs to read, as a type, and `ledgerbook-cli` only passes the flag, so another product reading runs gets the same answer.
- **What is recorded does not change,** and `list` and `show` still give every run. A failed run's numbers stay in the store.
- **The `--json` output and the `schema` document** carry `not_passed`, and the snapshot of the schema changes in the same change. This is a breaking change of what `summary` reports by default, allowed while the product is not public.

## Consequences

**Positive**
- A failed run no longer skews the figures of its group, whatever it measured.
- The reader sees how many runs were left out, so a failing measurement is not hidden.

**Negative**
- A summary of a group with failures reports fewer values than runs, which must be read with `not_passed`.
- The numbers of failed runs can only be seen with `--include-failed` or `show`.

## Alternatives considered

- **A failed run records no prediction.** It is narrower, but it throws away what was measured, and wall time and memory of a failed run would still skew a summary. Rejected.
- **Leave failed runs in and filter by hand.** There is nothing to filter on: `passed` is an observation, not a condition. Rejected.
- **A flag that leaves them out, off by default.** The default stays wrong for the measurements that need it, and a reader must know to ask. Rejected.
