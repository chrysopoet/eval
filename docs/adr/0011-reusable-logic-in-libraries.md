---
number: 0011
title: "Reusable logic lives in libraries, and a test uses ledgerbook as another product would"
type: decision
status: Proposed
date: 2026-12-03
amends: [0002]
needs: [0002, 0003, 0004, 0009]
---
# ADR 0011: Reusable logic lives in libraries, and a test uses ledgerbook as another product would

## Context

ledgerbook is meant to be used by other programs: `weighhouse` is planned to run on its runner and store, and other programs are to use it through a port. The product principles say a product must be usable by another "without a shim", and that the command is an adapter that holds no logic another caller would need.

When this was checked on 2026-12-03, the command did hold such logic. The command's crate was the largest, at 2,686 lines, and held:

- the workspace logic, which decides where a project's store is (24 functions, about 980 lines with their tests);
- the machine conditions of every run;
- the rule for which of three layers of conditions wins.

The command is a binary, so no other program can depend on it. A product that wanted to record into the same project store could shell out to the command or copy that logic. Nothing tested that the libraries were enough.

Decided with the user on 2026-12-03.

## Decision

- **Logic that another caller would need lives in a library crate.** The command parses arguments, calls the libraries, and prints the answer.
  - The workspace logic is the new crate `ledgerbook-workspace`. It uses the standard library only and depends on no other component of ledgerbook. It gives a caller `store_path(home, dir)`, the store file of the project a directory belongs to.
  - `machine_conditions` is in `ledgerbook-run`, the adapter that knows the machine.
  - `layer_conditions`, the order of the machine's, the run's and the caller's conditions, is in the core.
- **A library's errors carry no command line.** They say what happened. The command adds what to do next, in its own words, so a product that shows an error never tells its user to pass a flag it does not have.
- **A test uses ledgerbook as another product would.** The crate `ledgerbook-consumer` has no code; its tests use the library crates only, never the command. They find a project's store, run a spec with the adapters a product would choose, and read the results back. Anything that only the command knows shows up there as a test that cannot be written.
- **The dependency rules cover both new crates,** and the command depends on `ledgerbook-workspace`.

## Consequences

**Positive**
- A dependent product finds the store of its project with one call, by the same rule as the command.
- The command is an adapter, as the principles say, and its tests still cover its behaviour.
- A rule has one home: where a project's store is, what a machine's conditions are, and which condition wins.
- A change that takes something away from the libraries fails a test.

**Negative**
- Two more crates to keep, and a test that has to be updated when the way to use the libraries changes.
- The library's error text is plainer than the command's, which the command makes up for.

## Alternatives considered

- **Leave the logic in the command, and let products shell out to it.** Nothing to build, but it needs the command installed, parses text or JSON for what a call would return, and costs a process for each use. Rejected.
- **A facade crate that composes the runner with the real adapters.** One call to run a spec, but the composition is the application's choice (which adapters, which clock), and a facade would fix it. The consumer test shows the composition in about twenty lines instead. Rejected for now.
- **Put the workspace logic in the core.** One crate fewer, but the core would hold file-system rules, and the architecture principles keep the core free of adapters. Rejected.

## Open questions

- **A product that is not Rust.** Such a product would still use the command. This ADR does not help it.
- **The workspace crate's name and place.** It holds the logic that decides where data is kept. If a second kind of location is ever needed, the crate may split.
