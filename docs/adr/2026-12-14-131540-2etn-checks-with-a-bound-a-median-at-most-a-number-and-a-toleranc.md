+++
id = "chrysopoet/ledgerbook/2etn"
area = "interfaces"
needs = ["chrysopoet/ledgerbook/j3at"]

[[claim]]
id = "c1"
text = "A median bound is met when every group with figures has a median at most the bound, not met when one is over it or none has figures, and refused for an observation that is not numbers"
check = "test crates/ledgerbook/src/summary/checks.rs::a_median_bound_holds_only_when_every_group_with_figures_is_at_or_under_it"

[[claim]]
id = "c2"
text = "A tolerance lets the other group be better by at most that percent of its median, follows the observation's direction, and is refused for flags"
check = "test crates/ledgerbook/src/summary/checks.rs::a_tolerance_allows_the_other_group_better_by_at_most_that_percent_of_its_median"

[[claim]]
id = "c3"
text = "summary --require-median-at-most exits 0 when met and 3 when not, with its result in required.median_at_most, matching the schema"
check = "test crates/ledgerbook-cli/tests/summary.rs::summary_requires_a_median_at_most_a_bound"

[[claim]]
id = "c4"
text = "compare --tolerance with --require-not-worse exits 0 within the tolerance and 3 beyond it; without --require-not-worse, or not above 0, it is a usage error"
check = "test crates/ledgerbook-cli/tests/compare.rs::compare_allows_a_tolerance_with_require_not_worse"

[[claim]]
id = "c5"
text = "A median bound on a memory size without a unit is refused as unit_required, one with a unit is converted to the observation's unit, and a unit that does not convert is refused as unit_mismatch"
check = "test crates/ledgerbook/src/summary/checks.rs::a_median_bound_on_a_memory_size_needs_a_unit_and_is_converted"

[[claim]]
id = "c6"
text = "summary --require-median-at-most takes NUMBER with a unit, exits 2 with unit_required or unit_mismatch, and a bound in bytes against figures in MiB is judged in MiB"
check = "test crates/ledgerbook-cli/tests/summary.rs::a_median_bound_on_a_memory_size_needs_its_unit"
+++
# Checks with a bound: a median at most a number, and a tolerance for not worse

## Context

[ADR j3at](2026-12-03-153149-j3at-summary-and-compare.md) gave `summary` and `compare` their checks, which exit 3 when not met: `summary --require-passed` and `--require-one-value`, and `compare --require-better` and `--require-not-worse`. A product writes such a command as the check of a claim in its ADR.

Two kinds of claim have no check. Found on 2026-12-14 in another product's ADRs, whose two claims had none for this reason:

- **A bound on a median:** "the whole read takes a median of at most 20 ms". `summary` prints the median and checks nothing about it. `compare` needs a second group, and there is none: the bound is a number.
- **A tolerance:** "a read within 25 % of the host". `--require-not-worse` fails on any difference outside the noise, so it is stricter than the claim, and fails where the claim holds. `--require-better` is stricter still.

## Current State

- **`summary --require-median-at-most OBSERVATION=NUMBER[UNIT]`.** Exit 3 unless at least one group read has numbers of the observation, and the median of every such group is at most the number, in the observation's unit. A unit after the number (`12GiB`) is converted to the observation's unit by the rule of [ADR 23x5](2026-12-03-153149-23x5-services-observers-and-predictions.md); a unit that does not convert is refused as `unit_mismatch`. A number alone is in the observation's unit, except for a memory size, which is refused as `unit_required`. A group with no figures of it is not counted. The observation must be numbers: one that is flags, text or predictions is refused as `not_numeric` before anything is checked. `--group`, `--condition`, `--batch` and `--without-tag` choose the groups, as they do for the summary. Its result is in `required.median_at_most` in the JSON: the observation, the bound, the groups over it, and whether it was met.
- **`compare --tolerance PERCENT`, with `--require-not-worse` only.** The check is still met when the verdict names the other group as better, if the group's median is worse than the other group's by at most PERCENT % of the other's median. Worse follows the observation's direction. For predictions it is the median of the errors. Flags have no median, so a tolerance on flags is refused as `no_tolerance`. A tolerance without `--require-not-worse`, or one that is not a number above 0, is a usage error. The JSON's `required` gains `tolerance_percent`, null without one.
- **The rules are in the library,** `ledgerbook::summary`: `check_median_at_most` and `not_worse_within`. The command parses, calls them and prints, so another product that reads its measurements gets the same answer.

## Consequences

- A claim of a bound or a tolerance is checked by a command that runs `ledgerbook`, and its result is recorded like any check's.
- Two more error codes, `unit_required` and `unit_mismatch`. A claim that bounds a memory size writes the unit, such as `peak=12GiB`.
- One new error code, `no_tolerance`. The `schema` document changes: the two flags' results in `required`, and the new code. Its snapshot changes with it.
- A bound is a median only. A bound on the largest run, or a bound below which a number must stay for "higher is better" (at least), is not offered: no claim needs one yet. Each would be a flag of its own, added the same way.

## Alternatives considered

- **A bare number always in the observation's unit.** The first form. A bound of 19069665280 meant as bytes, against figures stored in MiB, was always met, and no test failed: seven recorded results held a vacuous pass. A memory bound needs its unit, so the figure and the bound cannot differ by a factor unseen. Rejected.
- **A unit required on every bound.** Safe, but `walk_ms=20` has only one meaning and the unit adds nothing there. Rejected: the rule is for memory sizes, the units that convert.

- **A bound written as an expression, such as `--require 'median(walk_ticks) <= 480000'`.** One flag for every bound, but a small language to parse, document and fuzz, for two uses. Rejected.
- **A tolerance on `--require-better` too.** "Better by at least N %" is another claim: no product makes it yet. Rejected until one does.
- **A tolerance in the absolute unit, such as `--tolerance 5ms`.** The claims are written in percent of the other group, and a percent works for any unit. Rejected.
- **A script that reads `--json` and compares the median.** A check outside the product, which the tools principle rules out, and one each product would write again. Rejected.
