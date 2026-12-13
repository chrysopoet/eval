+++
id = "qwvm"
title = "Drift is judged from eight numbers or more"
date = 2026-12-06
needs = ["yufv", "3agf"]
amends = ["yufv"]
supersedes = []

[[claims]]
id = "c1"
text = "Drift is judged only from at least eight numbers; fewer give no verdict"
check = "test crates/ledgerbook/src/workflow.rs::too_few_numbers_give_no_drift_verdict"

[[claims]]
id = "c2"
text = "Unchanged runs are flagged by chance in 2 of 70 orders at eight numbers"
check = "test crates/ledgerbook/src/workflow.rs::unchanged_runs_are_flagged_by_chance_in_2_of_70_orders_at_eight"

[[claims]]
id = "c3"
text = "A report flags drift from eight numbers, with its size"
check = "test crates/ledgerbook-cli/tests/cli.rs::a_report_flags_drift_from_eight_numbers_with_its_size"
+++
# ADR qwvm: Drift is judged from eight numbers or more

Approved by the owner's instruction of 2026-12-06 to fix the drift flag of `report` if it needed fixing.

## Context

ADR yufv flags a group as drifted when, with at least four numbers ordered by when they were recorded, the earlier and the later half do not overlap. A measurement of ledgerbook's reading commands (ADR 3agf), five runs per group, flagged 5 of its 12 groups, among them memory figures whose whole range was 0.03 MiB.

The flag is wrong by chance alone, not because of tight spreads. When nothing changed, every order of the numbers is equally likely, and two halves of `h` numbers fail to overlap in 2 of every C(2h, h) orders:

| Numbers in the group | Halves of | Flagged by chance alone |
|---|---|---|
| 4 or 5 | 2 | 33.3% |
| 6 or 7 | 3 | 10.0% |
| 8 or 9 | 4 | 2.9% |
| 10 or 11 | 5 | 0.8% |

Five runs a cell is the common spec, so a third of the groups a report showed were flagged for nothing. A flag that fires that often teaches people to ignore it. The flag also said nothing of size: a real creep of 0.2% and a jump of 35% looked the same.

## Decision

- **Drift is judged from at least eight numbers.** Below eight, `drifted` is null: too few to tell. At eight, unchanged runs are flagged 2.9% of the time, the first size under 5%. The rule is otherwise ADR yufv's: the earlier and the later half by time, which do not overlap.
- **The size is given.** Each row of a report has `drift_percent`: the median of the later half minus that of the earlier half, in percent of the earlier median. It is null when `drifted` is null or the earlier median is 0. The text says `drifted +0.3%`, and standard error gives the same percent.
- **The rule is the core's** (`workflow::drift`, which gives both), so every caller gets the same answer.

## Consequences

**Positive**
- A flag is rare when nothing changed, so it is worth reading.
- Its size says whether it matters.

**Negative**
- A spec with fewer than eight runs a cell gets no drift verdict. Its report says nothing, rather than something wrong; `order = "interleaved"` still guards it against drift.

## Alternatives considered

- **A threshold on the size** (flag only above some percent). Rejected: any number is arbitrary, and the size is now given, for the reader to judge.
- **A rank test between the halves** (Mann-Whitney). More power at the same size, but a second statistical rule beside the overlap rule that `compare` uses. Rejected for now.
- **Keeping four, and saying the chance in the text.** Rejected: a verdict that is wrong a third of the time is not made right by a footnote.
