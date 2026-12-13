+++
id = "yufv"
title = "A measurement workflow without wrappers"
date = 2026-12-06
needs = ["jxhm", "um53", "ezbt", "4fuu", "z86k"]
amends = ["jxhm", "um53"]
supersedes = []

[[claims]]
id = "c1"
text = "setup, prepare and cleanup are not timed, and a failing setup records nothing"
check = "test crates/ledgerbook-cli/tests/cli.rs::setup_prepare_and_cleanup_are_not_timed_and_a_failing_setup_records_nothing"

[[claims]]
id = "c2"
text = "Every spec run is one batch, selected by --batch last"
check = "test crates/ledgerbook-cli/tests/cli.rs::a_spec_run_is_one_batch_that_report_and_list_select"

[[claims]]
id = "c3"
text = "Order is cells, interleaved, or shuffled by a recorded seed"
check = "test crates/ledgerbook/src/workflow.rs::runs_go_cell_by_cell_round_by_round_or_shuffled_by_a_seed"

[[claims]]
id = "c4"
text = "report gives each group's percent and verdict against the baseline"
check = "test crates/ledgerbook/src/workflow.rs::a_report_gives_each_groups_percent_and_verdict_against_the_baseline"

[[claims]]
id = "c5"
text = "A group drifts when its earlier and later halves do not overlap"
check = "test crates/ledgerbook/src/workflow.rs::a_group_drifts_when_its_earlier_and_later_halves_do_not_overlap"

[[claims]]
id = "c6"
text = "Cells carry their own command, env and conditions, and the cell's values win"
check = "test crates/ledgerbook-runner/src/lib.rs::the_variables_reach_the_command_and_its_steps_and_a_cell_has_its_own_command"
+++
# ADR yufv: A measurement workflow without wrappers

Approved by the owner's instruction of 2026-12-06 to build every item of the list below but one (reading values from text output), in one ADR and one change.

## Context

Another product measured some fifty questions with ledgerbook in one day: how long a sandbox's build takes with each way of giving it a toolchain, against the host, Docker, a container runtime and a package manager. Every measurement went through ledgerbook, and every one needed work around it. What that work was, from the scripts it left (a dozen shell wrappers and twenty-three specs):

1. **Setup inside the timing.** Copying a project, copying images, starting a container and evaluating a package set landed in `wall_time`. Wrappers timed the part that mattered themselves, as an observation of their own.
2. **Tables by hand.** Medians, ranges and "57% slower" were copied into documents by hand, and two of them came out wrong.
3. **Runs mixed across sittings.** `summary` merged the runs of one group name from different days and setups, and the latest batch was picked out by parsing `list --json`.
4. **Drift.** A spec runs cell by cell, so every run of the baseline came before every run of the other cells. The host took 31 s in one sitting and 42 s in another, and a comparison within one sitting still saw a machine that changed under it.
5. **Conditions typed by hand.** Every spec repeated the machine, the build and the image, and the build was not recorded: a stale binary was measured once.
6. **Variants by template.** About ten specs were made from one by regular expressions, and a variable for one variant was passed through `env` wrappers.
7. **Runs that cannot be taken back.** Nine runs recorded from a mistake in a spec could neither be marked nor removed.
8. *(Not decided here: reading values from a command's text output. A command that prints text gets a `--json` output instead.)*
9. **Waiting.** Long specs were started with `nohup` and watched with polling loops.

The field check (read 2026-12-06): hyperfine has `--setup` (once before a set of runs), `--prepare` (before each run) and `--conclude` and `--cleanup`, none of them timed; parameter scans and lists; the first command as the reference, with a percent change and a factor; and Markdown, JSON and CSV exports with mean, standard deviation, median, minimum and maximum. It does not interleave or shuffle runs, keeps nothing between invocations, and records no conditions. ledgerbook keeps every run with its conditions and compares by spread; what it lacks is the list above.

## Decision

### 1. Untimed steps: `setup`, `prepare`, `cleanup`

- **`setup = [argv]`** runs once, before the first cell's first run. **`prepare = [argv]`** runs before every run, warm-up runs included. **`cleanup = [argv]`** runs after every run, whether it passed or not. Each is a command with placeholders, as `command` is, started through the same port, with the spec's time limit.
- **None of them is timed.** `wall_time`, the peak memory and every other observation are the command's alone.
- **A `setup` that fails stops the spec** before anything is recorded, with its own error (`setup_failed`, exit 1). A `prepare` or `cleanup` that fails makes its run one that did not pass, with the reason, and the spec goes on.

### 2. Batches

- **Every `spec run` is one batch,** and each run it records has the condition `batch`, an identifier the runner makes: the time it started and a random suffix, such as `20261206T153012-4f2a`. A spec may not name `batch` as a condition or a grid parameter.
- **`--batch ID` and `--batch last`** select the runs of one batch in `list`, `summary`, `compare` and `report`. `last` is the batch of the newest run of the measurement; the rule is the core library's, so every caller picks the same.

### 3. Reports

- **`ledgerbook report --measurement M --observation O [--baseline GROUP] [--markdown]`** prints one row per group: the count, the median, the range, the unit, and, against the baseline, the difference of medians in percent and the overlap verdict `compare` gives. With `--markdown` the table is Markdown, ready for a document; `--json` gives the same rows as data. The rows, the percent and the verdict are computed by the core library, from the same spreads as `summary` and `compare`, so a report never disagrees with them.
- **A report flags drift:** for a group of at least four runs, ordered by when they were recorded, the earlier and the later half are compared by the same overlap rule; halves that do not overlap are flagged, and the text output says so on standard error.

### 4. Order of runs

- **`order = "cells"`** (the default, as before), **`"interleaved"`**: round after round, each round running every cell once, warm-up rounds first; **`"shuffled"`**: as interleaved, each round in an order drawn from a seed, recorded as the condition `order_seed`, and given by `seed = N` to repeat it. Every run records the condition `order`.
- **A service with a cell lifetime needs `order = "cells"`;** a spec that asks for both is refused.

### 5. Automatic conditions

- **The machine's,** added to `os`, `arch` and `ledgerbook_version`: `cpu` (the processor's name), `cpus` (logical processors), `memory_bytes`, and `os_version`, each read where the system offers it and left out where it does not.
- **The source's:** when the spec file is in a git repository, `git_commit` and `git_dirty` (`true` or `false`), read by running `git` through the program port. With no `git`, or no repository, they are left out.
- **`[conditions_from]`:** a table of a condition's name and a command, run once at the start of the spec; its standard output, trimmed, is the condition's value. A command that fails stops the spec, as a `setup` does.
- **`[digests]`:** a table of a name and a file's path; the condition `<name>_sha256` is the SHA-256 of the file, read at the start. A file that cannot be read stops the spec.

### 6. Cells

- **`[[cell]]` entries** name variants that a grid cannot: each has a `name`, and may have its own `command`, `env`, `prepare` and `conditions`. The name is the value of the parameter `cell`, usable as `{cell}`, and is in the default group. With a `[grid]` as well, the cells are crossed with it.
- **`env = { NAME = "value" }`** is allowed at the top of a spec and in a cell, and is given to the command, `prepare` and `cleanup`; a cell's values win over the spec's. Values may hold placeholders.
- A spec without a top-level `command` needs a `command` in every cell.

### 7. Tags and removal

- **`ledgerbook tag --tag NAME RUN... ` and `--remove`** put and take a tag on runs, by id or by `--batch`. Tags are kept in a table of their own: a run itself is never changed. `list` and `show` show a run's tags, and `--without-tag NAME` leaves tagged runs out of `list`, `summary`, `compare` and `report`.
- **`ledgerbook rm RUN...` or `rm --batch ID`** removes runs. This amends ADR jxhm, which kept every run: a run recorded by a mistake stays otherwise forever. Removing data needs confirmation, by the principles of the command line: on a terminal the user types the number of runs; `--yes` skips it, and without a terminal or `--yes` nothing is removed (exit 2).

### 8. Background runs

- **`ledgerbook spec run --background FILE`** starts the same command as a process of its own, detached from the terminal, with its output in a log of the workspace's ledgerbook folder, and prints the job's identifier. **`ledgerbook status [JOB]`** lists the jobs, or one: running or finished, the exit code, the last progress line, and how many runs passed. A job is the command starting itself, not a measured program, so it does not go through ampoule's program port, whose programs end with the process that started them.

### Where the logic is

The core (`ledgerbook`) has the report's rows, the drift rule, the batch rule (`last`) and the order of rounds (from a seed). The spec crate reads the new fields. The runner runs the untimed steps, the order and the conditions. The SQLite store has the tags and the removal, behind the store port. The command only parses and prints. Schema version 2 of the store adds the table of tags; a store of version 1 is upgraded in place, and nothing is lost.

## Consequences

**Positive**
- A measurement that needs a fresh copy, a cold cache or a started container is one spec, with no wrapper, and its `wall_time` is the command's.
- A document's table comes from `report`, with the same numbers as `compare`, and a batch from one sitting is compared with itself.
- Drift is avoided by the order and seen by the report.
- A run is reproducible from its conditions: the commit, whether the tree was clean, the binary's digest.

**Negative**
- The spec format grows by eight fields, each one more thing to learn; the schema lists them all.
- A run can now be removed, so the store is no longer only appended to. Removal is explicit and confirmed.
- A background job is a process ledgerbook leaves running, which the user stops with the system's own tools if needed.
- The automatic conditions run `git` once per spec, and read files for digests.

## Alternatives considered

- **A wrapper tool of its own** that times parts of a run. Rejected: it would duplicate the runner and its record.
- **Timing only part of the command** (marks printed by the command). Rejected for now: untimed steps around the command cover every case met, without a protocol for commands.
- **Deleting nothing, only tags** (a run tagged `excluded`). Kept as tags, and removal added: a mistake should be removable, and a tag cannot shrink a store.
- **Batches as a column of the store.** Rejected: a condition is filtered already, and needs no new schema.
- **Reading values from text output** (item 8). Not decided: a command that prints text gets `--json` instead, which is a better interface for every caller.
