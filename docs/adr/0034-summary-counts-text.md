---
number: 0034
title: "Summary counts the values of a text observation in each group"
type: piece
status: Approved
date: 2026-12-10
amends: [0027]
needs: [0010, 0018, 0025, 0027, 0030]
---
# ADR 0034: Summary counts the values of a text observation in each group

Approved by the owner on 2026-12-10.

## Context

A spec records text with `[[observe]]` and `kind = "text"` ([ADR 0025](0025-observations-read-from-a-commands-json.md)), such as how a probe ended (`exited` or `fault`) and the class of a fault. `summary` skips text: with `--observation NAME` it says that no run has "a number, flag or prediction" of the name, and without it, a name that only text carries is left out ([ADR 0027](0027-discovery-and-plain-errors.md)). On 2026-12-10, another product's measurement had to know, for each group, how many runs gave each text. It read the runs with `list --json` and counted them with a script of its own, which the project's tools principle rules out.

Counting the values of a field per group is what a table tool does for a column of categories, such as `value_counts` in pandas or `GROUP BY value` with `COUNT(*)` in SQL. ledgerbook already keeps the groups, the batches and which runs passed, so the count belongs in `summary`.

## Decision

- **`summary` counts a text observation in each group:** every distinct value, with the number of runs that gave it, and the total. The values are ordered by count, the largest first, then by value, so the order is the same every time.
- **It reads the runs as for any other kind:** the runs that passed, or every run with `--include-failed` ([ADR 0018](0018-summary-reads-the-runs-that-passed.md)), and only the runs that match the filters ([ADR 0010](0010-scale.md)). A group whose every run was left out is listed with no figures, as for other kinds.
- **Without `--observation`, text names are summarised too,** in the order the names first appear. This amends [ADR 0027](0027-discovery-and-plain-errors.md), which left them out.
- **Text and another kind in one group is `mixed_kinds`,** as numbers and flags in one group are.
- **The library gives it:** `GroupSummary` gains `texts`, a `TextSummary` with the total and the counted values. The command prints it ([ADR 0011](0011-reusable-logic-in-libraries.md)).
- **`--json`:** each group gains `texts`, null for other kinds, else `{"total": N, "values": [{"value": TEXT, "count": N}]}` with every value. The schema describes it. This changes the JSON shape of `summary` and of `report`, and that is a breaking change.
- **Text output:** `values=` followed by the counts, each value quoted as in JSON, such as `values="fault":3,"exited":1`. At most ten values are shown, then `+N more`; `--json` has all of them.
- **`compare` is unchanged.** It still refuses a text observation (`not_numeric`, [ADR 0030](0030-many-runs-from-one-command-and-a-comparison-of-pass-rates.md)): two sets of categories have no difference of medians and no pass rate. **`report`** lists a text group with no median, as it does for flags, and its `--json` rows carry `texts`.
- **The empty answer** says "a number, flag, text or prediction".

## Consequences

- A measurement that records how a run ended reads its outcomes with `summary`, without a script.
- A text that differs in every run, such as a path or a message, lists as many values as runs. The text output is bounded to ten values; the JSON is as large as the runs `summary` reads, which [ADR 0010](0010-scale.md) already bounds by the filters.
- Tests: the library's `summarise` and `summarise_all` on text, mixed kinds, left-out runs and the order of values; the consumer crate reads text counts as another product would; the command's text and `--json` output, validated against the schema; the schema snapshot.

## Alternatives considered

- **Leave text out, and count with `list --json`.** Rejected: that is the script the tools principle rules out, and the owner asked for this extension.
- **A separate command, such as `ledgerbook count`.** Rejected: summarising an observation by group is `summary`'s job, and two commands for one job break the rule against duplicate ways to do it.
- **Show only the most frequent value.** Rejected: a measurement asks whether every run ended the same way, and that needs every value.
- **Let `compare` judge two groups of texts,** for example with a chi-squared test. Not now: no measurement has asked for it, and it can be added by its own ADR.

## Open questions

None.
