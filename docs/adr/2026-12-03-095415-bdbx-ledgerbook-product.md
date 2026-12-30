+++
id = "chrysopoet/ledgerbook/bdbx"
area = "product"

[[claim]]
id = "c1"
text = "A store file with a newer schema version is refused and left unchanged"
check = "test crates/ledgerbook-sqlite/src/lib.rs::a_newer_schema_is_refused_not_changed"

[[claim]]
id = "c2"
text = "The SQLite store passes the same store contract as the in-memory store"
check = "test crates/ledgerbook-sqlite/src/lib.rs::the_sqlite_store_passes_the_store_contract"

[[claim]]
id = "c3"
text = "Each crate depends only on the crates it is allowed"
check = "test crates/ledgerbook-cli/tests/architecture.rs::every_ledgerbook_crate_depends_only_on_its_allowed_crates"

[[claim]]
id = "c4"
text = "A product uses ledgerbook through the libraries only, and finds, runs and reads a store"
check = "test crates/ledgerbook-consumer/tests/consumer.rs::a_product_finds_the_store_of_its_project_runs_a_spec_and_reads_the_results"
+++
# ledgerbook: a product for measurements

## Context

Measurements are a large part of the work on chrysopoet. Today each is a standalone script. Each writes its own shape of JSON or JSONL, and each is written from scratch for one occasion.

- A re-run overwrites or duplicates earlier results, so results are hard to compare over time.
- Machine, engine version and settings are recorded in some files and missing from others.
- Measurements differ in kind: numeric series, pass or fail, lookups, predicted against measured, and repeated runs of one thing. Each needs its own code to read and chart.
- Repeated runs of one measurement give different numbers. No file says how much, or under what conditions.
- The same loop is rewritten each time: run a grid of conditions, repeat each cell, time it, parse the output, save it.

organisation 0007-product-development.md says new functionality is a product that other programs use through a port. A measurement store and runner have value on their own, and their interface is narrow: define, run, record, compare.

Other products are meant to use ledgerbook, through its runner and store. The product principles say a product must be usable by another without a shim, and that a command is an adapter that holds no logic another caller would need.

## Current State

### The product

**Stage:** incubating (2026-12-03).

- **Name and language:** `ledgerbook`, in Rust. Crates follow organisation ADR kftc.
- **What it is:** a store, a runner and a reader for measurements. It records every result with its conditions, runs measurements from declarative specs, and summarises them with their spread.
- **It stands alone** because nothing in it depends on models or engines. Its domain is measurements.
- **The product owns its types.** A program that uses it adapts to them through a port in its own core.
- **Repositories:** a product that uses ledgerbook depends on it through a path dependency while both develop side by side. A git tag is used once ledgerbook is stable.

### Layers

Each layer works without the ones above it.

1. **Record.** `ledgerbook record` takes one result as JSON on stdin or from a file: the measurement, an optional group, its observations (kind, value and unit) and its conditions. The operating system, the architecture, the ledgerbook version and the timestamp are filled in automatically. Anything else that can change the result, such as the engine and its version, is given by the caller as a condition (`--condition KEY=VALUE`), because ledgerbook cannot know what ran. Any script can record without its own storage code.
2. **Command adapter.** A measurement is a command plus how to read its output.
3. **Spec.** A declarative file names the command, a grid of parameters, the number of repetitions and warm-up runs, and which observers read which values. The runner executes every grid cell, repeats it, records each run with its conditions, and reports the spread. The spec is what a measurement is; scripts are only needed for what a spec cannot say.

The runner's observers cover the common cases with no code: wall time, pass or fail, peak memory, the memory of a service and the timings of an HTTP request. Layers 2 and 3 are decided in [ADR dz8c](2026-12-03-153149-dz8c-spec-and-runner.md), and the observers in [ADR 23x5](2026-12-03-153149-23x5-services-observers-and-predictions.md).

### Different kinds

- A measurement has a **kind** that says what its values mean: number with a unit, pass or fail, text, or predicted against measured. A new kind is added without changing the others.
- A kind declares how it is summarised and compared, and which direction is better, so tools need no per-measurement code.
- The original payload is kept next to the normalised values, so a new kind never loses data.

### Noise

- Repeated runs are stored as a group, never reduced to one number on write.
- A summary shows the spread (min, median, max, count), not only the mean.
- A comparison says when the difference is within the spread.
- The conditions that affect variance (for example warm or cold cache, background load, machine) are recorded with each run. The runner records what it can detect, and a spec may name more.

### Every run is kept

- A run is never overwritten and never updated. It records when it ran and its conditions: the machine, and whatever the caller or the spec adds. A run made from a spec also records the spec and its version.
- A single run is removed only by an explicit, confirmed command ([ADR yufv](2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)).
- Reports read the store ([ADR yufv](2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)).

### Storage: SQLite behind the store port

One file holds every run. The core defines the `RunStore` port (`insert`, `get`, `list`) and the rule for recording (`record`, which validates before it stores). The SQLite adapter is `ledgerbook-sqlite`.

- **Schema version.** The file records its schema version in `PRAGMA user_version`. A file with a newer version is refused, never changed.
- **Observations and conditions** are stored as JSON text in the same format as the input, so the stored form and the input form cannot drift.
- **Condition filters.** The SQLite adapter checks every requested pair with the core filter before parsing observation JSON. Excluded observations are never decoded. Use a full read to detect damage in them. Ordering, tags and limits still apply to matching runs.
- **The raw input** is kept as text, so a run can be read again exactly as it was given.
- **Filters** on measurement and group are done in SQL. Conditions are matched in Rust. Conditions are indexed when the data needs it, not before.
- **Contract tests.** The store contract lives in the test kit. Every store runs it on an empty store, so the in-memory and SQLite stores behave the same.
- Where the file lives is decided in [ADR tgwx](2026-12-03-102438-tgwx-workspaces-and-private-data.md).

### Layers are separate crates

The layers are separate components, so the runner can move to another product without changing the store. Under organisation 0004-architecture.md:

- **Each layer is its own component** with its own crate, named under organisation ADR kftc.
- **The store is the core.** It defines the domain types (measurement, kind, run, observation, condition) and the port it needs for persistence. No other layer reaches into its internals.
- **Layers talk through ports only.** The runner produces domain types and hands them to the record port. It never writes storage directly. The command adapter and observers return domain types, not runner types.
- **No layer depends on a higher one.** The store depends on nothing in ledgerbook. Record depends on the store. Spec and runner depend on the record port, the adapter and the observers.
- **Nothing in the runner depends on the product's binary or CLI.** The runner is a library that the CLI calls, so another product can call it directly.
- **A test enforces the rule.** A test in `ledgerbook-cli` reads each crate's manifest and fails when a crate depends on one it must not. A new crate needs a rule there first.
- **Extraction is a move, not a rewrite.** A change to that move needs an ADR.

The crates of the core:

| Crate | Kind | Depends on |
|---|---|---|
| `ledgerbook` | core: domain types, store port, recording, summary and comparison rules | nothing |
| `ledgerbook-json` | the JSON form of runs | `ledgerbook` |
| `ledgerbook-sqlite` | SQLite adapter of the store port | `ledgerbook`, `ledgerbook-json` |
| `ledgerbook-testkit` | in-memory store, fixtures, the store contract | `ledgerbook` |
| `ledgerbook-cli` | the `ledgerbook` binary | the crates above and the layers it calls |

The spec, runner, command-adapter and HTTP crates are listed in the ADRs that decide them.

### Reusable logic lives in libraries

- **Logic that another caller would need lives in a library crate.** The command parses arguments, calls the libraries, and prints the answer. `machine_conditions` is in `ledgerbook-run`, the adapter that knows the machine. `layer_conditions`, the order of the machine's, the run's and the caller's conditions, is in the core.
- **A library's errors carry no command line.** They say what happened. The command adds what to do next, in its own words, so a product that shows an error never tells its user to pass a flag it does not have.
- **A test uses ledgerbook as another product would.** The crate `ledgerbook-consumer` has no code; its tests use the library crates only, never the command. They find a project's store, run a spec with the adapters a product would choose, and read the results back. Anything that only the command knows shows up there as a test that cannot be written.

### Where the runner lives

- **The runner stays in ledgerbook.** The crates `ledgerbook-spec`, `ledgerbook-runner`, `ledgerbook-run` and `ledgerbook-http` remain in this repository, and the layers stay separate.
- **The rule for what belongs in ledgerbook:** it runs anything that can be described as a command, a service and a request, with no knowledge of what it measures. Code that needs to know what a model, an agent, a task or an engine is does not go into ledgerbook.
- **A product that measures a workload owns the workload.** Its tasks, its ports for the workload, and the metrics that only that workload produces belong to it. It records through ledgerbook and keeps no store of its own. It runs the workload in one of two ways: a spec runs the product's command, or the product composes `ledgerbook-runner` as a library, as `ledgerbook-consumer` does.
- **No separate runner product.** A runner without a store adds a product, a repository and a second tool to learn. Splitting them is a change of shape and needs its own ADR.
- **Process supervision is not ledgerbook's.** It comes from another product, as [ADR 23x5](2026-12-03-153149-23x5-services-observers-and-predictions.md) decides.

### Criteria

Set before the work, as organisation 0007-product-development.md requires. The criteria for another program to adopt ledgerbook in place of its own code are set by that program, not here.

- **Publish:**
  - It still meets organisation 0006-compatibility.md.
  - Its API has not changed while other products and the project's own measurement scripts were its only users.
  - The repository is checked for secrets and internal paths, and the name is re-checked on crates.io, Homebrew and `chrysopoet/`.

## Consequences

**Positive**
- One place for results, comparable across runs, machines and kinds.
- Noise is part of every result, so a difference is not mistaken for a change.
- Most one-off measurement scripts are replaced by a spec, so the same work is not written again.
- One file, no server, and it works the same on macOS, Linux and Windows (SQLite is bundled). A new storage engine is one adapter that passes the same contract.
- A refused newer file protects data written by a later version.
- A dependent product finds the store of its project and runs a spec with one set of libraries, and the command stays an adapter. A change that takes something away from the libraries fails a test.
- A product that measures a workload stays small: its tasks, its port and its metrics. It gains the runner without writing one.

**Negative**
- A larger product to build and keep, next to the main work.
- The runner needs care around process control, timeouts and resource limits, which must be tested.
- An existing script must print or record a run in ledgerbook's form, or be replaced by a spec.
- Condition filters still read each candidate row and decode its conditions.
- The schema is part of the format. Changing it needs a version bump and a migration.
- Two more crates to keep, and a consumer test that is updated when the way to use the libraries changes.
- Workloads that need more than a command, such as a multi-step agent session, must fit through the command and the service of the spec, or the product composes the library. A gap in the spec format is fixed in ledgerbook by its own ADR.

## Alternatives considered

- **Record only, scripts keep their own loops.** Smaller, but every measurement still rewrites the grid, repetition and timing code. Rejected.
- **A Python and SQLite helper kept with the scripts.** Fast, but it stays in this repository and cannot be used by another product through a port. Rejected.
- **Build the runner in `weighhouse`.** Keeps ledgerbook to storage, but it makes any timing of a plain command depend on an agent benchmark, and the store would have to be split from the runner that writes to it. Rejected.
- **A separate runner product.** Rejected: it offers little beyond existing tools such as `hyperfine`.
- **Workload code in ledgerbook behind a plugin.** Rejected: ledgerbook would know about models and agents, which its domain excludes.
- **MLflow, Weights & Biases, Bencher, Datasette.** They fit training runs or benchmarks of code, not mixed kinds and noise recorded the same way for every kind. Not adopted. They may still read exported data.
- **JSON Lines files.** Comparing and filtering grow harder over time, and appends from two processes need locking. Rejected.
- **DuckDB or Parquet.** A heavier dependency for a store this size. Rejected; another store is one adapter of the port.
- **A server database.** A single-user measurement log does not need a process to run and manage. Rejected.
- **Leave the logic in the command, and let products shell out to it.** Needs the command installed, parses text for what a call would return, and costs a process for each use. Rejected.
- **A facade crate that composes the runner with the real adapters.** The composition is the application's choice (which adapters, which clock). The consumer test shows it in about twenty lines. Rejected.
