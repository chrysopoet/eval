---
number: 0021
title: "The spec runner stays in ledgerbook; a product that measures a workload owns the workload, not the runner"
type: decision
status: Approved
date: 2026-12-04
amends: []
needs: [0001, 0006, 0008, 0016]
---
# ADR 0021: The spec runner stays in ledgerbook; a product that measures a workload owns the workload, not the runner

## Context

[ADR 0001](0001-ledgerbook-product.md) built the runner (layer 3) in ledgerbook's own crates, and left one question open: whether the runner later moves to another product, such as `weighhouse`. It keeps the layers separate so the move is possible, and defers the decision to when `weighhouse` is started.

The runner has grown since then ([ADRs 0006 to 0008](0006-spec-and-runner.md), [0015 to 0017](0015-service-memory-requests-and-predictions.md)). It runs a command over a grid, repeats and warms up each cell, applies a time limit, starts and stops a service, polls it until it is ready, sends an HTTP request, reads peak memory, and checks predictions. None of this depends on what is measured. It is used today by `proportion`, which measures memory, and it has no agent or model code.

A workload is a different thing: what runs under measurement. For `weighhouse` it is an agent working on tasks mined from a repository's history, with an agent port and metrics such as pass rate and cache reuse (the organisation plan, section 4).

Two options were considered for where the runner lives once `weighhouse` exists:

- move the runner into `weighhouse`;
- keep it in ledgerbook.

A third option, a separate runner product, was also considered.

## Decision

1. **The runner stays in ledgerbook.** The crates named in [ADR 0006](0006-spec-and-runner.md) (`ledgerbook-spec`, `ledgerbook-runner`, `ledgerbook-run`, `ledgerbook-http`) remain in this repository. This settles the open question of [ADR 0001](0001-ledgerbook-product.md), and the layers of that ADR stay separate.
2. **The rule that decides what belongs in ledgerbook:** ledgerbook runs anything that can be described as a command, a service and a request, with no knowledge of what it measures. Code that needs to know what a model, an agent, a task or an engine is does not go into ledgerbook.
3. **A product that measures a workload owns the workload.** Its tasks, its ports for the workload, and the metrics that only that workload produces belong to it. It records through ledgerbook and keeps no store of its own. It runs the workload in one of two ways:
   - a spec runs the product's command, so the product needs no runner code;
   - or the product composes `ledgerbook-runner` as a library, as `ledgerbook-consumer` does.
4. **No separate runner product now.** A runner without a store adds a product, a repository and a second tool to learn, and gives little on its own. The runner and the store are one tool from a spec to compared results. Splitting them is a change of shape, and would need its own ADR (the architecture principles, organisation level).
5. **Process supervision lives in the core of `ampoule`.** `ledgerbook-run` already starts, times and stops processes and their groups ([ADR 0008](0008-services.md)). Three products need the same: ledgerbook (one-shot commands and services), ampoule (a command in a sandbox) and firebox (a long-lived engine). Keeping a copy in each breaks the rule against duplication, so the logic has one home, the supervisor core of ampoule.
   - The supervisor is not a product of its own. It has no standalone value (the product definition in the product development principle requires that). It is the core of ampoule, which has value alone.
   - Its interface covers a one-shot command with a time limit, a long-lived handle whose state is read over time, a live memory reading, readiness, a bounded stderr tail, and interruption.
   - Ledgerbook and firebox depend on the core and never on a sandbox adapter. A sandbox policy is an adapter on top of the core, so a user can take the core alone (organisation compatibility principle, "a user takes only what it needs").
   - Moving the code from `ledgerbook-run` to ampoule is a later change. It is decided in ampoule's ADR, which comes before the code, as organisation ADR 0000 requires. Until then `ledgerbook-run` keeps the code.

## Consequences

**Positive**
- One runner, one spec format, one set of tests. Measurements of memory, time and HTTP requests do not depend on any workload product.
- `weighhouse` stays small: its tasks, its port and its metrics. It gains the runner without writing one.
- The rule in decision 2 gives a test for new work: if it needs to know what it measures, it goes to the product that owns that.

**Negative**
- ledgerbook must keep the runner's process and timing code working on all three systems, which it must already do.
- Workloads that need more than a command, such as a multi-step agent session, must fit through the command and the service of the spec, or the product composes the library. A gap in the spec format is fixed in ledgerbook by its own ADR.
- Ledgerbook depends on ampoule's core for process supervision, so the first move of that code is a change in two products, and ampoule must exist before ledgerbook can use it (decision 5).

## Alternatives considered

- **Move the runner into `weighhouse`.** Rejected. It makes `proportion`'s measurements, and any timing of a plain command, depend on an agent benchmark. The store would also have to be split from the runner that writes to it.
- **A separate runner product.** Rejected for now (decision 4). It adds a repository and a second tool, and a runner with no store offers little beyond existing tools such as `hyperfine`.
- **Put workload code in ledgerbook behind a plugin.** Rejected. A plugin for each workload makes ledgerbook know about models and agents, which its own domain excludes ([ADR 0001](0001-ledgerbook-product.md)).

## Open questions

- **Windows.** The supervisor's Windows mechanism (job objects) is needed by ampoule before ampoule meets the compatibility principle. Ampoule's sandbox mechanism on Windows is not yet chosen.
- **Plan update.** The organisation plan, decision 4 and step 16, should link here once this ADR is approved. Not changed in this draft.
