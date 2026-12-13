+++
id = "cyta"
title = "Choosing runs; comparing groups with no figures"
date = 2026-12-04
needs = ["5952", "ezbt"]
amends = ["ezbt"]
supersedes = []

[[claims]]
id = "c1"
text = "Comparing a group with no figures is no_figures, not mixed_kinds"
check = "test crates/ledgerbook/src/summary.rs::a_group_with_no_figures_is_refused_as_no_figures_not_as_a_mix"
+++
# ADR cyta: Choosing runs; comparing groups with no figures

## Context

[ADR ezbt](../4-data/ezbt-summary-reads-the-runs-that-passed.md) says that `summarise` and `compare_groups` both take which runs to read, as a type, so that the rule is in the library. Its implementation does not match that wording, for two reasons found while building it:

- `compare_groups` compares two groups that are already summarised. Their figures were chosen when `summarise` read the runs, so a parameter on `compare_groups` would change nothing.
- A group with no figures at all, because every run was left out or none carries the observation, cannot be compared. The library reported this as `mixed_kinds`, which names the wrong cause. The command never reached that error, because it checks for groups with no figures first and reports `not_numeric`.

## Decision

- **The choice of runs is made once, in `summarise`.** `compare_groups` takes summaries and follows the choice they were made with. This is how ADR ezbt's rule reaches `compare`: the command summarises with the choice the flag gives. Another product gets the same rule by summarising with `Runs`.
- **Comparing a group with no figures is `no_figures`** (exit 2 for the command), with a message that names the observation. It is not `mixed_kinds`. A group with numbers and a group with flags, or with predictions, are still `mixed_kinds`.
- **The command still refuses a group with no numbers or predictions before comparing,** as `not_numeric`, which says what the person can do: `--include-failed`, when runs were left out. This check is about what the command can compare, and stays in the command.

## Consequences

**Positive**
- The error names the cause, for every caller of the library.
- The rule for which runs are read is in one place, `summarise`.

**Negative**
- `compare_groups` cannot be called with a choice of runs. A caller that wants another choice summarises again.
- `ledgerbook schema` lists one more error code, `no_figures`.

## Alternatives considered

- **A `Runs` parameter on `compare_groups`.** It would be ignored, and it would suggest the choice is made again. Rejected.
- **Keep `mixed_kinds`.** It names a cause that is not the one that happened. Rejected.
- **Move the command's `not_numeric` check into the library.** It would change what a group of flags reports today. Not done in this change.
