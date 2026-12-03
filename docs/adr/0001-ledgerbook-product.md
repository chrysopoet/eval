---
number: 0001
title: "ledgerbook: a product for measurements"
type: decision
status: Approved
date: 2026-12-03
amends: []
needs: []
---
# ADR 0001: ledgerbook: a product for measurements

## Context

Measurements are a large part of the work on chrysopoet and cr8. Today each is a standalone script: `src/measurements/tools/` here, `tools/models/measure.py` and `tools/eval/runstats.py` in cr8. Each writes its own shape of JSON or JSONL, and each is written from scratch for one occasion.

- A re-run overwrites or duplicates earlier results, so results are hard to compare over time.
- Machine, engine version and settings are recorded in some files and missing from others.
- Measurements differ in kind: numeric series, pass or fail, lookups, predicted against measured, and repeated runs of one thing. Each needs its own code to read and chart.
- Repeated runs of one measurement give different numbers. No file says how much, or under what conditions.
- The same loop is rewritten each time: run a grid of conditions, repeat each cell, time it, parse the output, save it.

organisation 0007-product-development.md says new functionality is a product that cr8 uses through a port. A measurement store and runner have value outside cr8, and their interface is narrow: define, run, record, compare.

## Decision

**Stage:** incubating (2026-12-03).

- **Name and language:** `ledgerbook`, in Rust. Crates follow organisation ADR 0001.
- **Storage:** SQLite behind the store port, decided in [ledgerbook ADR 0002](0002-storage.md). Specs are TOML files, decided with the spec layer.
- **Repositories:** cr8 uses ledgerbook through a path dependency while both develop side by side. A git tag is used once ledgerbook is stable.
- **What it is:** a store, a runner and a reader for measurements. It records every result with its conditions, runs measurements from declarative specs, and summarises them with their spread.
- **It replaces in cr8:** the recording and reading half of `tools/models/measure.py` (`eval/models/measurements.jsonl`, `show`, and the reading in `choose`), and the file handling of `tools/eval/runstats.py`. Running a model and the choice rule stay in cr8.
- **It stands alone** because nothing in it depends on models, engines or cr8. Its domain is measurements.
- **The product owns its types.** cr8 adapts to them through a port in its core.

### Layers

Built in this order. Each layer works without the ones after it.

1. **Record.** `ledgerbook record` takes one result as JSON on stdin or from a file: kind, values, unit and tags. The machine, engine version and timestamp are filled in automatically. Any script can record without its own storage code.
2. **Command adapter.** A measurement is a command plus how to read its output. The command's stdout is parsed into observations, so an existing script works unchanged.
3. **Spec.** A declarative file names the command, a grid of parameters, the number of repetitions and warm-up runs, and which observers read which values. The runner executes every grid cell, repeats it, records each run with its conditions, and reports the spread. The spec is what a measurement is; scripts are only needed for what a spec cannot say.

Built-in observers cover the common cases with no code: wall time, time to first output, peak resident memory, HTTP timings, token counts, and pass or fail from an exit code.

### Separation of the layers

The layers are separate components, so the runner can move to another product, such as `weighhouse`, without changing the store. Under organisation 0004-architecture.md:

- **Each layer is its own component** with its own crate, named under organisation ADR 0001: the store, the record interface, the command adapter, the spec and runner, and the observers.
- **The store is the core.** It defines the domain types (measurement, kind, run, observation, condition) and the port it needs for persistence. No other layer reaches into its internals.
- **Layers talk through ports only.** The runner produces domain types and hands them to the record port. It never writes storage directly. The command adapter and observers return domain types, not runner types.
- **No layer depends on a higher one.** The store depends on nothing in ledgerbook. Record depends on the store. Spec and runner depend on the record port, the adapter and the observers. A CI check fails on any other dependency, as organisation 0004-architecture.md requires.
- **Nothing in the runner depends on the product's binary or CLI.** The runner is a library that the CLI calls, so another product can call it directly.
- **Extraction is a move, not a rewrite.** Moving the spec and runner to another product means moving their crates and their tests. A change to that move needs an ADR.

### Different kinds

- A measurement has a **kind** that says what its values mean. The first kinds: number with a unit, pass or fail, text, and predicted against measured. A new kind is added without changing the others.
- A kind declares how it is summarised and compared, and which direction is better, so tools need no per-measurement code.
- The original payload is kept next to the normalised values, so a new kind never loses data.

### Noise

- Repeated runs are stored as a group, never reduced to one number on write.
- A summary shows the spread (min, median, max, count), not only the mean.
- A comparison says when the difference is within the spread.
- The conditions that affect variance (for example warm or cold cache, background load, machine) are recorded with each run. The runner records what it can detect, and a spec may name more.

### Every run is kept

- A run is never overwritten. It records when it ran, what ran it, the spec and its version, the machine, and free-form tags.
- Charts and reports read the store. How they are drawn is not decided here.

### Criteria

Set before the work, as organisation 0007-product-development.md requires.

- **Replacement:**
  - Contract tests for record, list, run and compare pass against both cr8's current JSONL code and ledgerbook.
  - All 25 lines of `eval/models/measurements.jsonl` import, and `measure.py choose` gives the same choice from ledgerbook as from the file, for every context length cr8 uses.
  - The long-thread runs' `runstats.py` tables match when read from ledgerbook.
  - It meets organisation 0006-compatibility.md.
- **Publish:**
  - It still meets organisation 0006-compatibility.md.
  - Its API has not changed while cr8 and chrysopoet's `measurements` were its only users.
  - The repository is checked for secrets and internal paths, and the name is re-checked on crates.io, Homebrew and `chrysopoet/`.

## Consequences

**Positive**
- One place for results, comparable across runs, machines and kinds.
- Noise is part of every result, so a difference is not mistaken for a change.
- Most one-off measurement scripts are replaced by a spec, so the same work is not written again.
- cr8's flat files go away once the criteria are met.
- The spec and runner can move to another product, such as `weighhouse`, without changing the store.

**Negative**
- A larger product to build and keep, next to the main work.
- The runner needs care around process control, timeouts and resource limits, which must be tested.
- Existing Python scripts need a way in, until they are replaced or ported.
- Layers 2 and 3 overlap with the planned `weighhouse` product (see open questions).

## Alternatives considered

- **Record only, scripts keep their own loops.** Smaller, but every measurement still rewrites the grid, repetition and timing code. Rejected.
- **A Python and SQLite helper inside `src/measurements`.** Fast, but it stays in this repository and cannot replace cr8's code through a port. It would be thrown away when the product starts. Rejected.
- **Build the runner in `weighhouse`.** Keeps ledgerbook to storage, and fits "weighs models against a standard". Rejected for now, because the runner needs the store from the start and the scope is not yet settled; see open questions.
- **MLflow, Weights & Biases, Bencher, Datasette.** They fit training runs or benchmarks of code, not mixed kinds and noise recorded the same way for every kind. Not adopted. They may still read exported data.

## Open questions

- **Relation to `weighhouse`.** Its planned role ("weighs models against a standard") is close to layers 2 and 3. Deferred: ledgerbook is designed on its own now, and the split is decided when `weighhouse` is started. The user decides then.
- **How the repositories work together** (path or git dependency, or a Cargo `[patch]`): decided before the first code, as organisation 0007-product-development.md says. The user decides.
- **Storage engine** (for example SQLite behind a port), and the spec format (TOML is the proposal). Each is a piece ADR, after this one.
- **Glossary terms** (measurement, kind, run, observation, condition, spec, observer) are added to the organisation glossary before they appear in code. The user and the AI model decide the words together.
- **Naming doc:** `ledgerbook` is not in the family table of organisation anvil_naming_decision.md yet.
- **The organisation's family list** ("a family of 14 products") and `README.md` change to 15 once this is approved.
- **Script-to-tool rule:** the measurement scripts I write one-off stay scripts until you decide whether a repeated kind of work becomes a spec or an observer.
