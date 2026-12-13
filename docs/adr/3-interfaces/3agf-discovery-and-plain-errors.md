+++
id = "3agf"
title = "Store queries, clear name errors, plain output"
date = 2026-12-06
needs = ["jxhm", "j3at", "n462", "ezbt", "yufv"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "measurement list gives each measurement's runs, groups, batches and observations"
check = "test crates/ledgerbook/src/overview.rs::an_overview_counts_runs_groups_batches_and_observations_by_measurement"

[[claims]]
id = "c2"
text = "A wrong measurement or observation is refused with the names that exist"
check = "test crates/ledgerbook/src/overview.rs::a_wrong_name_is_refused_with_the_names_that_exist"

[[claims]]
id = "c3"
text = "Filters that leave no run give an empty answer, with exit 0"
check = "test crates/ledgerbook-cli/tests/cli.rs::names_that_exist_with_filters_that_leave_no_run_are_an_empty_answer"

[[claims]]
id = "c4"
text = "A batch id is its UTC start and four digits of its seed"
check = "test crates/ledgerbook/src/workflow.rs::a_batch_id_is_its_start_in_utc_and_four_digits_of_its_seed"

[[claims]]
id = "c5"
text = "The schema document matches its snapshot"
check = "test crates/ledgerbook-cli/tests/cli.rs::the_schema_document_matches_its_snapshot"
+++
# ADR 3agf: Store queries, clear name errors, plain output

Approved by the owner's instruction of 2026-12-06 to make every change of a review of ledgerbook against the principles in one ADR and one change.

## Context

People and AI models use ledgerbook through the whole project, and an agent often comes to a workspace whose runs it did not record. A review against the principles, using the command as they do, found:

1. **Nothing says what a store holds.** No command lists the measurements, their observations with kind and unit, their groups or their batches. An agent reads `list --json` and works them out.
2. **A wrong name looks like an empty answer.** `summary --measurement slepy --observation wall_time` prints `no runs carry that observation` and exits 0. An agent takes that as "no data". Principle 0001: fail loudly.
3. **`summary` needs `--observation`,** though "summarise this measurement" is the first question asked.
4. **A usage error loses its meaning.** `summary --measurement m` prints `the following required arguments were not provided:; see --help`: only the first line of clap's message is kept, and the missing argument is on the next.
5. **`--measurement` is required by `summary`, `compare` and `report`,** but checked by hand, so their usage line shows it as optional.
6. **Text that reads poorly:** `show` prints `recorded at: 1796570376310 ms since 1970`; `list` shows no time and no batch; `report --markdown` without `--baseline` has an empty `Against -` column; `list --limit 1` says "the newest 1 runs"; help text cites ADR numbers a user of the binary cannot read; the help of `spec run` is one paragraph of eleven sentences; the error for a literal brace in a placeholder does not say how to write one.
7. **A batch's identity is made by the command** (`jobs::new_batch`), so a product that runs a spec through the libraries invents its own form. Principle 0006: how a value is worked out is in a library.
8. **The schema's layout is not the project's.** chrysopoet principle 0005 says `input` holds the input of every command that reads input; the spec sits beside it at the top level.

The field check, for item 1: MLflow lists experiments and the metric names of their runs (`mlflow experiments search`, `search_runs`); hyperfine keeps nothing between invocations, so it has nothing to list. None of them refuses a misspelled metric with the names that exist.

## Decision

### 1. `ledgerbook measurement list`

- **One entry per measurement** of the runs that match the usual filters (`--measurement`, `--group`, `--condition`, `--batch`, `--without-tag`): the number of runs, when the first and the last were recorded, the groups, the number of batches and the last batch (the rule of `--batch last`), and each observation with its kind, unit, direction and the number of runs that carry it. A name recorded with two units or kinds is listed once for each, so a mix shows.
- **The rows are the core's** (`overview::describe`). It reads runs one at a time through a new method of the store port, `scan`, which visits the runs that match, oldest first. Its default reads `list`; the SQLite store streams its rows, so the memory held is the overview's, not the store's. A store passes the contract: `scan` visits the same runs as `list`.
- **The command is a noun and a verb** (principle 0005): `measurement list`. `list` keeps listing runs.

### 2. A wrong name is refused with the names that exist

- **When `summary`, `compare` or `report` find no runs that carry the observation,** the core says why (`overview::check_names`): no run of the store has the measurement (`UnknownMeasurement`), or no run of the measurement has the observation (`UnknownObservation`). Each carries the names that exist, sorted.
- **The codes are `unknown_measurement` and `unknown_observation`,** exit 2. A group that is not there (`no_such_group`) also lists the groups that are.
- **The JSON error has a `known` field** with those names, for these three codes only, so a caller gets them as data, not from the message.
- **When the names exist and the filters leave no run,** the answer is empty, exit 0, and standard error says that no run matched.

### 3. `summary` reads every observation by default

- **Without `--observation`,** `summary` summarises each observation of the measurement's runs, in the order they first appear; text observations are left out, as before. With it, only that one.
- **Its JSON is one shape:** `{ "measurement", "summaries": [ { "observation", "groups" } ] }`. This is a breaking change of the `summary` output, allowed before stage 4 by organisation 0006-compatibility.md; the rows are the core's (`summary::summarise_all`).

### 4. Usage

- **A usage error keeps clap's message:** every line before `Usage:`, joined, so the missing or wrong argument is named.
- **`--measurement` is a required flag** of `summary`, `compare` and `report`, so their usage line and help show it.

### 5. Text

- **Times are UTC, as ISO 8601:** `show` prints `recorded at: 2026-12-06T15:19:36.310Z`; `list` has a time column and a batch column (`-` when none). The JSON keeps `recorded_at_ms`.
- **`report` without a baseline** has no column against one, in text and in Markdown.
- **A cut list says** "the newest run" or "the newest N runs".
- **Help text names no ADR.** A command's help is one short line in the list, with its detail under `--help`.
- **The error for a brace** that is not a placeholder says to write `{{` and `}}`.

### 6. The batch's identity is the core's

- **`workflow::new_batch(now_ms, entropy)`** gives the batch's id (`20261206T153012-4f2a`) and the seed of a shuffled order, and **`workflow::utc(ms)`** the date and time of an instant, which the id and the text use. The command gives the entropy it reads from the system; a test gives a fixed one.

### 7. The schema's layout

- **`input` holds one schema per kind of input:** `input.run`, read by `record` and printed by the command of `run`, and `input.spec`, read by `spec check` and `spec run`. Each is complete in itself.
- **`observations` stays at the top level.** It is the list of names a caller passes back, which the general principle 0005 asks the schema to list; the project's three parts do not name it.
- **`outputs` gains `measurement_list`,** and the error's `known`.

## Consequences

**Positive**
- An agent learns what a store holds with one command, and a misspelled name tells it the right one, as data.
- `summary --measurement M` answers the first question in one call.
- A usage error says what is missing; times and tables read without help.
- A product that runs a spec through the libraries gets the same batch ids as the command.

**Negative**
- The `summary` JSON and the schema's `input` change shape: a script that read them must change. None in the project does.
- `measurement list` reads every run that matches, one at a time: its cost grows with the store, as `summary`'s does (ADR j3at).
- One more method on the store port, with a default.

**Measured** with ledgerbook (measurement `reading-commands-at-scale` in this repository's workspace), a release build on an Apple M5 Pro with 24 GB, 2026-12-06, on stores generated as in ADR j3at (10 measurements, three observations per run), five runs per cell after one warm-up, the medians: `measurement list` of the whole store took 35 ms at 10,000 runs and 183 ms at 100,000, at 11 MiB at both sizes, since the runs are streamed (`list --all` held 934 MiB at 100,000 in ADR j3at). `summary` of every observation of one measurement took 42 ms and 25 MiB at 100,000, within the noise of `summary` of one observation (41 ms).

## Alternatives considered

- **`ledgerbook measurements`,** a noun alone. Rejected: commands are verbs, grouped by noun (principle 0005).
- **Aggregating in SQL** (`json_each` over the observations). Faster, but the rules of the overview would sit in the adapter, and again in every other store. Rejected until a measurement shows the scan is slow.
- **A second `summary` shape** when `--observation` is given. Rejected: one command, one shape.
- **Suggesting the nearest name** ("did you mean"). Rejected for now: the list of names is short, and a caller can choose from it.
- **Local time in text.** Rejected: UTC needs no time-zone data and reads the same on every machine.
