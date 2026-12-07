---
number: 0031
title: "Programs are started through sequester, the supervisor, not through ampoule"
type: decision
status: Approved
date: 2026-12-07
amends: [0021, 0022, 0023]
needs: [0021, 0022]
---
# ADR 0031: Programs are started through sequester, the supervisor, not through ampoule

## Context

[ADR 0022](0022-processes-through-ampoule.md) moved ledgerbook's process code to the core of ampoule, and [ADR 0021](0021-the-runner-stays-in-ledgerbook.md) recorded that process supervision lives there, not in a product of its own. ledgerbook used only ampoule's `ampoule` and `ampoule-process` crates, yet it shared ampoule's repository, stage and publish criteria, which include a whole sandbox: ledgerbook could not be published on crates.io before ampoule was.

The supervisor is now sequester, a product of its own (sequester ADR 0001), with the same code and the same rules (sequester ADR 0002). ampoule depends on it and no longer has a supervisor ([ampoule ADR 0062](https://github.com/chrysopoet/ampoule)).

## Decision

- **The `Program` port is sequester's.** `ledgerbook-run` and `ledgerbook-runner` depend on the `sequester` crate, and the command and `ledgerbook-consumer` compose `sequester-process`. ledgerbook no longer depends on ampoule.
- **Nothing else changes.** The types, the errors, `wait_ready`, the probe of a `ready` URL, the group's memory of ADR 0023, the streamed output of ADR 0030, and the command's error and exit codes are as before. Only the crate names in the code change.
- **The dependency test of the command lists sequester's crates** in place of ampoule's.
- **ADR 0021's line that supervision lives in ampoule's core** is replaced by this one: it lives in sequester, a product of its own. The runner still stays in ledgerbook.

## Consequences

**Positive**
- ledgerbook depends on a small supervisor and on workroom, and can be published once sequester is, without waiting for a sandbox.
- A reader of ledgerbook's dependencies sees what it uses: a supervisor, not a sandbox.

**Negative**
- One more repository is checked out beside ledgerbook while they are developed side by side.

## Alternatives considered

- **Stay on ampoule.** ampoule no longer has the supervisor, so there is nothing to stay on. Rejected.
- **Take the supervisor's code back into ledgerbook.** Another product would copy it again, and the platform code with its `unsafe` would be written twice. Rejected, as in ADR 0022.
