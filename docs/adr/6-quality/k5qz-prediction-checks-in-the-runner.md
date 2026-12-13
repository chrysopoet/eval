+++
id = "k5qz"
title = "Prediction checks that need observations: the runner"
date = 2026-12-04
needs = ["um53", "s8f8"]
amends = ["s8f8"]
supersedes = []

[[claims]]
id = "c1"
text = "The runner refuses a prediction it cannot pair with a run before anything runs"
check = "test crates/ledgerbook-runner/src/lib.rs::a_prediction_the_runs_cannot_pair_is_refused_before_anything_runs"

[[claims]]
id = "c2"
text = "Prediction names are unique and none is measured by another"
check = "test crates/ledgerbook-spec/src/lib.rs::prediction_names_are_unique_and_none_is_measured_by_another"
+++
# ADR k5qz: Prediction checks that need observations: the runner

## Context

[ADR s8f8](../2-design/s8f8-service-memory-requests-and-predictions.md) says that `ledgerbook-spec` owns the format and "the checks above": among them, that a prediction's `name` is not an observation the runner records, and that its `of` is a number whose unit converts.

Three of these checks need the table of what the runner records (`RECORDED`, [ADR um53](../3-interfaces/um53-spec-and-runner.md)): its names, which of them are numbers, their units, and which a spec records at all (for example `service_peak_memory` only with a run lifetime). The table lives in `ledgerbook-runner`, which depends on `ledgerbook-spec`. The spec crate cannot read it without a dependency pointing the wrong way.

## Decision

- **`ledgerbook-spec` checks what the format alone decides:** the fields, their kinds, unique names, placeholders, and a `name` that is not `of` or another prediction.
- **`ledgerbook-runner` checks what needs its table,** in one function, `check(spec)`: a prediction's `name` is not one the runner records; its `of`, when it is an observation the runner records, is a number that runs of this spec record; and the units convert.
- **Every caller that reads a spec calls both before anything runs:** `spec check`, `spec run` and `Runner::run`. A spec is refused with `spec_invalid` either way, so the behaviour of ADR s8f8 is unchanged.
- **An `of` the command prints** can only be checked when the command prints it, as ADR s8f8 implies; a unit that does not convert, or a value that is not a number, then stops the spec with `spec_invalid`.

## Consequences

**Positive**
- Dependencies keep pointing one way, and the table of recorded observations stays in one place.

**Negative**
- The checks of one spec are in two crates, and a caller that uses only `ledgerbook-spec` gets the format's checks without the runner's.

## Alternatives considered

- **Move `RECORDED` into `ledgerbook-spec`.** The spec crate would know what the runner observes, which is the runner's business. Rejected.
- **Move `RECORDED` into the core.** The core would hold the runner's observers. Rejected for the same reason.
