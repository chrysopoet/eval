+++
id = "gv7s"
title = "Observe entries name the value to find"
date = 2026-12-12
needs = ["um53", "z86k"]
amends = ["z86k"]
supersedes = []

[[claims]]
id = "c1"
text = "A run passes only when an entry's equals value is found; a mismatch names the pointer, found value and required value"
check = "test crates/ledgerbook-runner/src/lib.rs::a_run_whose_equals_value_differs_is_not_passed_and_says_what_it_must_be"

[[claims]]
id = "c2"
text = "equals must be of the entry's kind and is checked against the output"
check = "test crates/ledgerbook-spec/src/lib.rs::an_equals_value_must_be_of_the_entrys_kind_and_is_checked_against_the_output"
+++
# ADR gv7s: Observe entries name the value to find

Approved by the owner on 2026-12-12, who asked for this extension when the belljar loop needed a run to fail when the program inside it exits with a status other than 0.

## Context

A run passes when its command exits 0, prints JSON, and every `[[observe]]` pointer finds a value of its entry's kind ([ADR z86k](z86k-observations-read-from-a-commands-json.md)). The kind is checked but not the value. A tool that reports its own failure as a field (such as `"status": 1`) therefore passes, and a measurement of a failed run is recorded as a pass. Belljar's `run --json` exits 0 whatever its program's status, so every profile spec had to be checked by hand until this change.

## Decision

- **An `[[observe]]` entry may have `equals`:** the value its pointer must find. It is of the entry's kind: a number for a `number`, `true` or `false` for a `flag`, a string for `text`. Absent, any value of the kind passes, as before.
- **A run passes only when, in addition to ADR z86k's rules, every entry with `equals` finds that value.** A number is compared as a number, so `0` and `0.0` are the same.
- **A run whose pointer finds a value of the kind that is not the `equals` value** is recorded as not passed, as ADR z86k records a failed run. The reason names the pointer, what it found and what it must be: `'/status' is 1 where observe 'status' must be 0`.
- **A value of another kind** is still reported as ADR z86k reports it (found nothing, or another kind), not as a mismatch.
- **`spec check` refuses an `equals` of another kind** with `spec_invalid`, the detail naming the entry, as it refuses any other malformed entry.
- **`schema` describes `equals`** with the kind it must have, and the parser and the schema accept and refuse the same entries.
- **The observation is still recorded** for a run that passes, with the value found.

## Consequences

**Positive**
- A program's own failure field is a failed run, with the reason, and no spec needs a second check.
- Measurement specs can state what a valid run is, in the spec, where it can be read and reviewed.

**Negative**
- A spec that named no `equals` behaves as before. A spec that does name one may now record fewer passing runs than it did, which is the intent.

## Alternatives considered

- **A separate `[[expect]]` table.** Rejected: it would repeat the pointer and the kind of an `[[observe]]` entry, so one fact would sit in two places.
- **A pass condition as an expression (`/status == 0`).** Rejected for now: it is a small language to keep, test and document. `equals` covers the case the loop needed. An expression can come later, by a new ADR, if a value must be compared to something other than a constant.
- **Checking the value in the measured program's wrapper.** Rejected: it is the wrapper that ADR z86k removed, and it is not seen by `spec check`.
