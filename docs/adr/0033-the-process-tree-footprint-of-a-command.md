---
number: 0033
title: "The process-tree footprint of a command, recorded on macOS"
type: piece
status: Approved
date: 2026-12-09
amends: []
needs: [0031, 0032]
---
# ADR 0033: The process-tree footprint of a command, recorded on macOS

Proposed on 2026-12-09 and approved by the owner on 2026-12-09.

## Context

A measurement of a sandbox that starts a microVM needs the memory of the whole sandbox, not of the process ledgerbook started. The VM runs in `ampoule-krun-runner`, a child of the program that ledgerbook starts, and `peak_memory` covers only that program's own process. The runner is in another process group, so sequester's group figures (ADR 0002 of sequester) miss it too.

sequester ADR 0008 adds `tree_peak_footprint` to a command's execution: on macOS, the largest, over samples taken every 5 ms while the command runs, of the physical footprint of the command's process and of every process below it by parent ID. It is a lower bound of the tree's peak.

## Decision

ledgerbook records that figure as the observation `tree_peak_footprint`, in MiB, lower is better, for a command run without copies, on macOS only. It is recorded when sequester gives a figure, and absent otherwise, as `service_peak_footprint` is.

- It is recorded with each run of a command, alongside `peak_memory`. On macOS `peak_memory` is the largest of the command and the processes it waited for, so the two are not the same measure: `tree_peak_footprint` is the sum over the tree, and `peak_memory` is one maximum (sequester ADR 0008).
- Its `when` says it is a sampled lower bound at 5 ms, so a reader does not take it for an exact peak.

## Consequences

- The observation is one more entry of the recorded table, so `ledgerbook schema` lists it with its system, and the schema snapshot changes.
- The measurement for belljar, which compares a microVM with gvx, records this observation with `peak_memory`, so the two can be read together. Its result is not part of this decision.
- A test checks that the observation is recorded when sequester gives a figure and not when it does not.
- Runs recorded before this change keep their `peak_memory`. On macOS, that figure may already include the processes below the command, so a comparison of memory with an earlier run needs that stated.

## Alternatives considered

- **Record the group's footprint.** Sequester gives it only for services, and it misses processes outside the command's group, such as the VM runner.
- **Sample the tree in ledgerbook.** It would duplicate process supervision, which sequester owns (ADR 0031).
- **Record a sum of per-process peaks.** A process that ends before the end is lost, so the sum would understate without saying so.
