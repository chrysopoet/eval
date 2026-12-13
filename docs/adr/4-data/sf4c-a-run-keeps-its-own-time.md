+++
id = "sf4c"
title = "A run may give its measured time"
date = 2026-12-03
needs = ["jxhm", "dz8c"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "An optional recorded_at_ms is kept as the run's own time in show output"
check = "test crates/ledgerbook-cli/tests/cli.rs::a_run_measured_earlier_is_recorded_with_its_own_time"

[[claims]]
id = "c2"
text = "The reader refuses times that are not whole milliseconds since 1970"
check = "test crates/ledgerbook-json/src/lib.rs::a_time_that_is_not_whole_milliseconds_since_1970_is_refused"

[[claims]]
id = "c3"
text = "The schema refuses every time the reader refuses"
check = "test crates/ledgerbook-json/tests/properties.rs::the_schema_refuses_a_time_the_reader_refuses"
+++
# ADR sf4c: A run may give its measured time

## Context

ledgerbook stamps every run with the time it is recorded (`recorded_at_ms`). That is right for a run recorded as it is measured. It is wrong for results measured earlier and recorded now, such as the lines of another product's results file that it moves into ledgerbook. Each of those lines carries the time it was measured, and the product orders its results by that time. Stamped with the time of the import, every line has nearly the same time, and the order and the dates are lost.

Keeping the time as a condition was considered (see Alternatives). The user chose this extension on 2026-12-03.

## Decision

- **The run input has an optional `recorded_at_ms`:** the time the run was measured, in whole milliseconds since 1970, not negative. Without it, or with `null`, the run is stamped with the time it is recorded, as before.
- **It is the same field as the stored run's,** so a run that `show --json` prints and a run that `record` reads name the time the same way.
- **It applies wherever a run is read:** `record`, and the output of the command that `run` and `spec run` start. A spec run's failed attempt, which ledgerbook makes itself, is stamped by the runner's clock.
- **The parser and the schema check it the same way:** a property test gives both the same times, and the schema document's snapshot shows the field.

## Consequences

**Positive**
- Results measured earlier keep their dates and their order, and can be compared with later runs.

**Negative**
- A run's time can come from outside, so the newest run is the one measured last, not always the one recorded last.

## Alternatives considered

- **Keep the time as a condition.** No change to ledgerbook, but conditions are facts that can change the result, and a time in them makes every run's conditions differ. Rejected.
- **A flag on `record` only.** An import of many lines would have to start `record` once per line with its own flag, and `run` could not use it. Rejected.
