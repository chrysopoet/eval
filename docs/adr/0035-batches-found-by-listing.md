---
number: 0035
title: "Batches are listed in full and shown on each run, and a missing batch names the workspace that has it"
type: decision
status: Proposed
date: 2026-12-10
amends: []
needs: [0026, 0027]
---
# ADR 0035: Batches are listed in full and shown on each run, and a missing batch names the workspace that has it

## Context

A measurement's runs come in batches, one for each `spec run` ([ADR 0026](0026-a-measurement-workflow-without-wrappers.md)). On 2026-12-10, checking a product's measurements, the owner's agent could not find the batches it needed, for three reasons:

- `measurement list` shows only the newest batch of each measurement, as "2 batches, the last ID". The older batch IDs are not shown anywhere a reader can see them.
- `list --json` gives each run's fields without a batch field. The batch ID is only in `conditions`, so a reader must know to look there, and `list --batch ID` is the only way to select by it.
- A batch lives in one workspace ([ADR 0003](0003-data-location.md)). Looked up in the wrong workspace, `--batch ID` finds nothing and says nothing more, so the reader cannot tell a wrong batch ID from a batch kept in another project's workspace.

## Decision

- **`measurement list` shows every batch of each measurement,** each with its ID, its run count and its time. The one-line summary is kept, and the full list is shown with `--json`, or with a flag the command help names.
- **Each run carries its batch.** `list` and `show` print the batch ID of a run, and `list --json` and `show --json` gain a `batch` field with the batch ID, or null when the run has none. The schema describes the field. This is an addition to the JSON shape, not a breaking change.
- **A `--batch` lookup that finds nothing names the workspace that has the batch,** when another workspace of this machine holds it. The error keeps its code and says where the batch is, with the workspace name and folder. It does not read other workspaces' data beyond the batch IDs.

## Consequences

- A reader finds a batch from `measurement list` alone, and reads its runs without parsing `conditions`.
- Scripts that read `list --json` get a new `batch` field; they do not break.
- The lookup in other workspaces reads more than one store, so it must stay cheap: it is run only when the batch is not found in the current workspace.

## Alternatives considered

- **Keep the summary line and tell readers to use `list --batch`.** Rejected: a reader who does not know the ID cannot find it, and the batch cannot be found from the summary.
- **Put the batch in the run's observations.** Rejected: observations are measured values; a batch is part of the run's identity, as the conditions are.
- **Search every workspace for every lookup.** Rejected for the first version: it reads every store on the machine on each miss. Only the miss case reads other workspaces, and only to report where a batch is.

## Open questions

- **Which other workspaces are searched.** Owner decides: all workspaces under `~/.chrysopoet/workspaces/`, or only those the workroom lists for the same user. The default proposed here is the workroom list.
- **Whether `measurement list` shows every batch by default or only with a flag.** Owner decides. The proposal is every batch, since the summary line already hides them.
