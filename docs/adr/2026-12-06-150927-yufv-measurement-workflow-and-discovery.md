+++
id = "chrysopoet/ledgerbook/yufv"
area = "interfaces"
needs = ["chrysopoet/ledgerbook/bdbx", "chrysopoet/ledgerbook/dz8c", "chrysopoet/ledgerbook/j3at"]

[[claim]]
id = "c1"
text = "setup, prepare and cleanup are not timed, and a failing setup records nothing"
check = "test crates/ledgerbook-cli/tests/spec.rs::setup_prepare_and_cleanup_are_not_timed_and_a_failing_setup_records_nothing"

[[claim]]
id = "c2"
text = "Every spec run is one batch, selected by --batch last"
check = "test crates/ledgerbook-cli/tests/spec.rs::a_spec_run_is_one_batch_that_report_and_list_select"

[[claim]]
id = "c3"
text = "Order is cells, interleaved, or shuffled by a recorded seed"
check = "test crates/ledgerbook/src/workflow.rs::runs_go_cell_by_cell_round_by_round_or_shuffled_by_a_seed"

[[claim]]
id = "c4"
text = "report gives each group's percent and verdict against the baseline"
check = "test crates/ledgerbook/src/workflow.rs::a_report_gives_each_groups_percent_and_verdict_against_the_baseline"

[[claim]]
id = "c5"
text = "A group drifts when its earlier and later halves do not overlap"
check = "test crates/ledgerbook/src/workflow.rs::a_group_drifts_when_its_earlier_and_later_halves_do_not_overlap"

[[claim]]
id = "c6"
text = "Cells carry their own command, env and conditions, and the cell's values win"
check = "test crates/ledgerbook-runner/tests/runner/workflow_lines.rs::the_variables_reach_the_command_and_its_steps_and_a_cell_has_its_own_command"

[[claim]]
id = "c7"
text = "measurement list gives each measurement's runs, groups, batches and observations"
check = "test crates/ledgerbook/src/overview.rs::an_overview_counts_runs_groups_batches_and_observations_by_measurement"

[[claim]]
id = "c8"
text = "A wrong measurement or observation is refused with the names that exist"
check = "test crates/ledgerbook/src/overview.rs::a_wrong_name_is_refused_with_the_names_that_exist"

[[claim]]
id = "c9"
text = "Filters that leave no run give an empty answer, with exit 0"
check = "test crates/ledgerbook-cli/tests/record_and_list.rs::names_that_exist_with_filters_that_leave_no_run_are_an_empty_answer"

[[claim]]
id = "c10"
text = "A batch id is its UTC start and four digits of its seed"
check = "test crates/ledgerbook/src/workflow.rs::a_batch_id_is_its_start_in_utc_and_four_digits_of_its_seed"

[[claim]]
id = "c11"
text = "The schema document matches its snapshot"
check = "test crates/ledgerbook-cli/tests/store.rs::the_schema_document_matches_its_snapshot"

[[claim]]
id = "c12"
text = "Drift is judged only from at least eight numbers; fewer give no verdict"
check = "test crates/ledgerbook/src/workflow.rs::too_few_numbers_give_no_drift_verdict"

[[claim]]
id = "c13"
text = "Unchanged runs are flagged by chance in 2 of 70 orders at eight numbers"
check = "test crates/ledgerbook/src/workflow.rs::unchanged_runs_are_flagged_by_chance_in_2_of_70_orders_at_eight"

[[claim]]
id = "c14"
text = "A report flags drift from eight numbers, with its size"
check = "test crates/ledgerbook-cli/tests/summary.rs::a_report_flags_drift_from_eight_numbers_with_its_size"

[[claim]]
id = "c15"
text = "measurement list shows each measurement's batch count and last batch"
check = "test crates/ledgerbook-cli/tests/record_and_list.rs::measurement_list_names_the_last_batch_of_a_spec_run"

[[claim]]
id = "c16"
text = "status counts a job's runs from the store by its batch, not from its log"
check = "test crates/ledgerbook-cli/tests/jobs.rs::a_background_run_is_followed_with_status_until_it_ends"

[[claim]]
id = "c17"
text = "status lists the jobs newest first, at most ten unless --all"
check = "test crates/ledgerbook-cli/tests/jobs.rs::status_lists_the_jobs_newest_first_at_most_ten_unless_all"
+++
# A measurement workflow without wrappers: steps, batches, reports and discovery

## Context

A product that measured some fifty questions with ledgerbook in one day needed work around it for every one, in a dozen shell wrappers and twenty-three specs. Without the decisions below, a measurement meets these problems:

1. **Setup inside the timing.** Copying a project, copying images, starting a container or evaluating a package set lands in `wall_time`, unless a wrapper times the part that matters itself.
2. **Tables by hand.** Medians, ranges and "57% slower" are copied into documents by hand, and two of them came out wrong.
3. **Runs mixed across sittings.** `summary` merges the runs of one group name from different days and setups, and the latest batch is picked out by parsing `list --json`.
4. **Drift.** Cell by cell, every run of the baseline comes before every run of the other cells, so a machine that changes under the measurement looks like a difference.
5. **Conditions typed by hand.** Every spec repeats the machine, the build and the image, and the build is not recorded.
6. **Variants by template.** Specs are made from one by regular expressions, and a variable for one variant is passed through `env` wrappers.
7. **Runs that cannot be taken back.** Runs recorded from a mistake in a spec can be neither marked nor removed.
8. **Waiting.** Long specs are started with `nohup` and watched with polling loops.

People and AI models use ledgerbook through the whole project, and an agent often comes to a workspace whose runs it did not record. It must learn from ledgerbook what a store holds. A wrong name must not look like an empty answer (`summary --measurement slepy` printing that no runs carry the observation, with exit 0, is taken by an agent as "no data"). A usage error must name the missing argument, a batch must be found from `measurement list`, and a drift flag must not fire by chance on unchanged runs.

The tool hyperfine has `--setup`, `--prepare`, `--conclude` and `--cleanup`, none of them timed, and a reference command with a percent change. It does not interleave or shuffle runs, keeps nothing between invocations and records no conditions. MLflow lists experiments and the metric names of their runs. None of them refuses a misspelled metric with the names that exist.

## Current State

### Untimed steps: `setup`, `prepare`, `cleanup`

- **`setup = [argv]`** runs once, before the first cell's first run. **`prepare = [argv]`** runs before every run, warm-up runs included. **`cleanup = [argv]`** runs after every run, whether it passed or not. Each is a command with placeholders, as `command` is, started through the same port, with the spec's time limit.
- **None of them is timed.** `wall_time`, the peak memory and every other observation are the command's alone.
- **A `setup` that fails stops the spec** before anything is recorded, with its own error (`setup_failed`, exit 1). A `prepare` or `cleanup` that fails makes its run one that did not pass, with the reason, and the spec goes on.

### Batches

- **Every `spec run` is one batch,** and each run it records has the condition `batch`, an identifier made from the time it started in UTC and a short random suffix, such as `20261206T153012-4f2a`. A spec may not name `batch` as a condition or a grid parameter.
- **The core makes the identifier,** with `workflow::new_batch(now_ms, entropy)`, which also gives the seed of a shuffled order, and `workflow::utc(ms)` for the date and time the id and the text use. The command gives the entropy it reads from the system; a test gives a fixed one. A product that runs a spec through the libraries gets the same ids.
- **`--batch ID` and `--batch last`** select the runs of one batch in `list`, `summary`, `compare`, `report` and `measurement list`. `last` is the batch of the newest run of the measurement; the rule is the core library's, so every caller picks the same.
- **Each run carries its batch.** `list` and `show` print it, and `list --json` and `show --json` have a `batch` field, the batch ID or null. The schema describes it.
- **A `--batch` lookup that finds nothing names the workspace that has the batch,** when another workspace registered by Workroom for the current user holds it. Standalone databases stay local. The error keeps its code and says where the batch is, with the workspace name and folder. It reads no other workspace's data beyond the batch IDs, and only when the batch is not found in the current one.

### Order of runs

- **`order = "cells"`** (the default): cell by cell. **`"interleaved"`**: round after round, each round running every cell once, warm-up rounds first. **`"shuffled"`**: as interleaved, each round in an order drawn from a seed, recorded as the condition `order_seed`, and given by `seed = N` to repeat it. Every run records the condition `order`.
- **A service with a cell lifetime needs `order = "cells"`** ([ADR 23x5](2026-12-03-153149-23x5-services-observers-and-predictions.md)); a spec that asks for both is refused.

### Automatic conditions

- **The machine's,** added to `os`, `arch` and `ledgerbook_version`: `cpu` (the processor's name), `cpus` (logical processors), `memory_bytes`, and `os_version`, each read where the system offers it and left out where it does not.
- **The source's:** when the spec file is in a git repository, `git_commit` and `git_dirty` (`true` or `false`), read by running `git` through the program port. With no `git`, or no repository, they are left out.
- **`[conditions_from]`:** a table of a condition's name and a command, run once at the start of the spec; its standard output, trimmed, is the condition's value. A command that fails stops the spec, as a `setup` does.
- **`[digests]`:** a table of a name and a file's path; the condition `<name>_sha256` is the SHA-256 of the file, read at the start. A file that cannot be read stops the spec.

### Cells and variables

- **`[[cell]]` entries** name variants that a grid cannot: each has a `name`, and may have its own `command`, `env`, `prepare` and `conditions`. The name is the value of the parameter `cell`, usable as `{cell}`, and is in the default group. With a `[grid]` as well, the cells are crossed with it.
- **`env = { NAME = "value" }`** is allowed at the top of a spec and in a cell, and is given to the command, `prepare` and `cleanup`; a cell's values win over the spec's. Values may hold placeholders.
- A spec without a top-level `command` needs a `command` in every cell.

### Tags and removal

- **`ledgerbook tag --tag NAME RUN...` and `--remove`** put and take a tag on runs, by id or by `--batch`. Tags are kept in a table of their own: a run itself is never changed. `list` and `show` show a run's tags, and `--without-tag NAME` leaves tagged runs out of `list`, `summary`, `compare`, `report` and `measurement list`.
- **`ledgerbook rm RUN...` or `rm --batch ID`** removes runs. This is the one way a run leaves the store, so a run recorded by a mistake does not stay for ever. Removing data needs confirmation: on a terminal the user types the number of runs; `--yes` skips it; without a terminal or `--yes` nothing is removed (exit 2).
- **The SQLite store** has the tags and the removal behind the store port. Schema version 2 adds the table of tags; a store of version 1 is upgraded in place, and nothing is lost.

### Background runs

- **`ledgerbook spec run --background FILE`** starts the same command as a process of its own, detached from the terminal, with its output in a log of the workspace's ledgerbook folder, and prints the job's identifier. **`ledgerbook status [JOB]`** lists the jobs, the newest first and at most ten unless `--all`, or one: running or finished, the exit code, the last progress line, its batch, and how many of the batch's runs in the store completed and did not, by the core's rule. The job writes its batch beside its record when it begins it; a job with no batch has no counts. A job is the command starting itself, not a measured program, so it does not go through the program port, whose programs end with the process that started them.

### Reports and drift

- **`ledgerbook report --measurement M --observation O [--baseline GROUP] [--markdown]`** prints one row per group. Numeric rows give the count, the median, the range, the unit, and, against the baseline, the difference of medians in percent and the noise verdict `compare` gives. Without a baseline there is no column against one. With `--markdown` the table is Markdown, ready for a document; `--json` gives the same rows as data. The rows, the percent and the verdict are the core's, from the same spreads as `summary` and `compare` ([ADR j3at](2026-12-03-153149-j3at-summary-and-compare.md)), so a report never disagrees with them.
- **Text reports compare exact counts.** The Ampoule target comparison needs to distinguish reproducible output from equal dependency lists. Show the number of eligible values, the missing count and the same bounded list as summary. Keep groups missing the observation. Compare every value and count with the baseline, including values outside the displayed list. Missing eligible values or no samples on either side leave the comparison incomplete. Exclude failed runs unless requested. Reject text mixed with other kinds. JSON retains the complete group counts and null numeric verdicts.
- **A report flags drift.** For a group, ordered by when its runs were recorded, the earlier and the later half are compared by the rule `compare` uses for two groups ([ADR j3at](2026-12-03-153149-j3at-summary-and-compare.md)), and halves that differ beyond the noise are flagged. The text output says so on standard error.
- **Drift is judged from at least eight numbers.** Below eight, `drifted` is null: too few to tell. Unchanged runs, whose every order is equally likely, are flagged by chance in 2 of every C(2h, h) orders for halves of `h` numbers: 33% at four or five numbers, 10% at six or seven, and 2.9% at eight, the first size under 5%.
- **The size is given.** Each row has `drift_percent`: the median of the later half minus that of the earlier half, in percent of the earlier median. It is null when `drifted` is null or the earlier median is 0. The text says `drifted +0.3%`, and standard error gives the same percent.
- **The rule is the core's** (`workflow::drift`, which gives both), so every caller gets the same answer.

### Discovery: what a store holds

- **`ledgerbook measurement list`** gives one entry per measurement of the runs that match the usual filters (`--measurement`, `--group`, `--condition`, `--batch`, `--without-tag`): the number of runs, when the first and the last were recorded, the groups, the number of batches, and each observation with its kind, unit, direction and the number of runs that carry it. A name recorded with two units or kinds is listed once for each, so a mix shows.
- **Every batch is shown,** each with its ID, its run count and its time. The one-line summary with the last batch is kept, and the full list follows by default in text and JSON. `--compact` omits the per-batch details.
- **The rows are the core's** (`overview::describe`). It reads runs one at a time through a method of the store port, `scan`, which visits the runs that match, oldest first. Its default reads `list`; the SQLite store streams its rows, so the memory held is the overview's, not the store's. A store passes the contract: `scan` visits the same runs as `list`.
- **The command is a noun and a verb** (principle 0005): `measurement list`. `list` keeps listing runs.
- **A wrong name is refused with the names that exist.** When `summary`, `compare` or `report` find no runs that carry the observation, the core says why (`overview::check_names`): no run of the store has the measurement (`unknown_measurement`), or no run of the measurement has the observation (`unknown_observation`). Each carries the names that exist, sorted, and the exit code is 2. A group that is not there (`no_such_group`) also lists the groups that are.
- **The JSON error has a `known` field** with those names, for these three codes only, so a caller gets them as data, not from the message.
- **When the names exist and the filters leave no run,** the answer is empty, exit 0, and standard error says that no run matched.

### Plain output

- **A usage error keeps clap's message:** every line before `Usage:`, joined, so the missing or wrong argument is named. `--measurement` is a required flag of `summary`, `compare` and `report`, so their usage line and help show it.
- **Times are UTC, as ISO 8601:** `show` prints `recorded at: 2026-12-06T15:19:36.310Z`; `list` has a time column and a batch column (`-` when none). The JSON keeps `recorded_at_ms`. UTC needs no time-zone data and reads the same on every machine.
- **A cut list says** "the newest run" or "the newest N runs".
- **Help text names no ADR.** A command's help is one short line in the list, with its detail under `--help`.
- **The error for a brace** that is not a placeholder says to write `{{` and `}}`.

### The schema's layout

- **`input` holds one schema per kind of input:** `input.run`, read by `record` and printed by the command of `run`, and `input.spec`, read by `spec check` and `spec run`. Each is complete in itself.
- **`observations` stays at the top level.** It is the list of names a caller passes back, which the general principle 0005 asks the schema to list.
- **`outputs` has `measurement_list`,** and the error shape has `known`.

### Where the logic is

The core (`ledgerbook`) has the report's rows, the drift rule, the batch rule and its identifier, the order of rounds (from a seed) and the overview. The spec crate reads the new fields. The runner runs the untimed steps, the order and the conditions. The command only parses and prints.

## Consequences

**Positive**
- A measurement that needs a fresh copy, a cold cache or a started container is one spec, with no wrapper, and its `wall_time` is the command's.
- A document's table comes from `report`, with the same numbers as `compare`, and a batch from one sitting is compared with itself.
- Drift is avoided by the order and seen by the report, and a flag is rare when nothing changed, so it is worth reading. Its size says whether it matters.
- A run is reproducible from its conditions: the commit, whether the tree was clean, the binary's digest.
- An agent learns what a store holds with one command, finds a batch from `measurement list` alone, and a misspelled name tells it the right one, as data. A usage error says what is missing, and times and tables read without help.

**Negative**
- The spec format grows by many fields, each one more thing to learn; the schema lists them all.
- A run can be removed, so the store is not only appended to. Removal is explicit and confirmed.
- A background job is a process ledgerbook leaves running, which the user stops with the system's own tools if needed.
- The automatic conditions run `git` once per spec, and read files for digests.
- A spec with fewer than eight runs a cell gets no drift verdict. Its report says nothing, rather than something wrong; `order = "interleaved"` still guards it against drift.
- `measurement list` reads every run that matches, one at a time: its cost grows with the store, as `summary`'s does.
- One more method on the store port, with a default.
- The lookup of a batch in other workspaces reads more than one store, so it runs only when the batch is not found in the current one.

## Alternatives considered

- **A wrapper tool of its own** that times parts of a run. It would duplicate the runner and its record. Rejected. **Timing only part of the command** (marks printed by the command): untimed steps cover every case met, without a protocol for commands. Rejected.
- **Deleting nothing, only tags.** A tag cannot shrink a store, and a mistake should be removable. Both are kept.
- **Batches as a column of the store.** A condition is filtered already, and needs no new schema. Rejected.
- **Reading values from a command's text output.** A command that prints text gets `--json` instead, which is a better interface for every caller. Rejected.
- **A threshold on the size** for drift, or **keeping four numbers and saying the chance in the text.** Any threshold is arbitrary, and the size is given for the reader to judge; a verdict that is wrong a third of the time is not made right by a footnote. Rejected.
- **`ledgerbook measurements`,** a noun alone. Commands are verbs, grouped by noun. Rejected.
- **Aggregating the overview in SQL.** Faster, but the rules would sit in the adapter, and again in every other store. Rejected.
- **A second `summary` shape** when `--observation` is given. One command, one shape. Rejected.
- **Suggesting the nearest name** ("did you mean"). The list of names is short, and a caller can choose from it. Rejected.
- **Local time in text.** Rejected: UTC needs no time-zone data.
- **Keep only the summary line of batches and tell readers to use `list --batch`,** or **put the batch in the run's observations.** A reader who does not know the ID cannot find it, and a batch is part of a run's identity, not a measured value. Rejected.
- **Search every workspace for every lookup.** It reads every store on the machine on each miss. Rejected.
- **Counting a job's runs from the words of its log.** It was used first. A change of wording, such as the flag's rename to `completed`, made every older job show none, with no test failing. Rejected: the runs are counted from the store.
- **Listing every job, the oldest first.** The list grows with every job, and the running one sinks to its end. Rejected.
