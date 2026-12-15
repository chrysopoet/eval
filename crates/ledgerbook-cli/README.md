# ledgerbook-cli

The `ledgerbook` command. It parses arguments, calls the other components and prints the answer; it holds no logic another caller would need. It depends on every library component, and on none of the test crates. It follows the command-line rules of the organisation's principle 0005. The exact options of each command are printed by `ledgerbook <command> --help`, and `ledgerbook --help` ends with how to start.

## Commands

| Command | Does |
|---|---|
| `record` | Stores one run from JSON, from standard input or `--file`. `--condition KEY=VALUE` adds a condition |
| `run -- COMMAND` | Runs the command, which prints one run as JSON, and records it, with the program but not its arguments. Nothing is recorded if it fails ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md), [ADR tgwx](../../docs/adr/2026-12-03-102438-tgwx-workspaces-and-private-data.md)) |
| `spec check FILE` | Checks a spec, including what it says of the observations the runner records, and lists its cells with their commands, services, copies and predictors. Runs nothing |
| `spec run FILE` | Runs every cell of a spec and records each run, as one batch whose id it prints. Every read command takes `--batch ID` or `--batch last`, and `--without-tag NAME`. Progress goes to standard error ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)) |
| `measurement list` | What the store holds: one entry per measurement, with its runs, when the first and last were recorded, its groups, its batches and the last, and its observations with kind, unit and direction. Takes the filters of `list`. The overview is `describe` of the core ([ADR yufv](../../docs/adr/2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)) |
| `list`, `show ID` | Reads runs, with the time each was recorded, in UTC, and its batch. `list` shows the newest 1000 that match, in time order; `--limit N` and `--all` change that, and a cut is said on standard error and by `truncated` in the JSON ([ADR j3at](../../docs/adr/2026-12-03-153149-j3at-summary-and-compare.md)) |
| `report` | One row per group of one observation: count, median, range, unit, and against `--baseline` the percent and whether the difference is within the noise; a group of eight numbers or more whose earlier and later halves differ beyond the noise is flagged as drifted, with how far its median moved. `--markdown` prints a Markdown table ([ADR yufv](../../docs/adr/2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)) |
| `tag --tag NAME RUN...`, `rm RUN...` | Put or take (`--remove`) a tag on runs, or remove them; by id or `--batch`. `rm` asks for the number of runs on a terminal, `--yes` skips it, and without either nothing is removed (exit 2, `not_confirmed`) |
| `spec run --background FILE`, `status [JOB]` | Start a spec as a process of its own, its output in `jobs/` beside the store, and follow it: running or finished, the exit code, the last line, the runs that passed |
| `summary`, `compare` | The spread of each group, for every observation of the measurement or for `--observation`, or the comparison of two groups of one observation (`--a`, `--b`). For a `predicted` observation, the spread of the error and of the signed error, in percent ([ADR j3at](../../docs/adr/2026-12-03-153149-j3at-summary-and-compare.md)). For text, each distinct value with the runs that gave it, at most ten in the text output and all in `--json`; `compare` refuses text |
| `schema` | Prints the JSON Schema of every input (`input.run`, `input.spec`) and every `--json` output, the error codes, and the observations every spec run records, with the system each is recorded on when it is not every system and whether a spec with copies records it, and how the copies' numbers are combined |

The spec format is in [`ledgerbook-spec`](../ledgerbook-spec/README.md), the observations a spec run records are in [`ledgerbook-runner`](../ledgerbook-runner/README.md), and the run format is in [`ledgerbook-json`](../ledgerbook-json/README.md).

`summary` and `compare` leave out the runs that failed (`passed` false) from every observation but `passed`, and show how many as `not_passed` per group (a field in the text only when above 0, always in `--json`); `--include-failed` reads every run ([ADR j3at](../../docs/adr/2026-12-03-153149-j3at-summary-and-compare.md)). A group whose every run was left out is listed with no figures, and `compare` refuses it with `no_figures`. `compare` compares numbers and predictions by their medians and a rank test (Mann-Whitney, two-sided, within the noise above 0.05, or while the ranges overlap), and flags by their counts: the share of true in each group and the p-value of Fisher's exact test, two-sided, within the noise above 0.05; a flag against a number is `mixed_kinds`, and text is `not_numeric` ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)).

`list`, `measurement list`, `summary`, `compare` and `report` take the filters `--measurement`, `--group`, `--condition KEY=VALUE` (which can be repeated), `--batch` and `--without-tag`; `summary`, `compare` and `report` require `--measurement`. When they find nothing, a measurement or an observation that no run has is refused (`unknown_measurement`, `unknown_observation`, exit 2), as is a group that is not there (`no_such_group`), each with the names that are; names that exist with filters that leave no run give an empty answer, and standard error says so ([ADR yufv](../../docs/adr/2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)). ledgerbook adds the conditions `os`, `arch` and `ledgerbook_version` to every run it records; the run's own conditions override them, and `--condition` overrides both. The machine's conditions are `machine_conditions` of [`ledgerbook-run`](../ledgerbook-run/README.md), and the order is `layer_conditions` of the core, so every program that records gives the same answer.

## Data and workspaces

The data of one project is in `~/.chrysopoet/workspaces/<workspace>/ledgerbook/ledgerbook.db`. The workspace is [workroom](https://github.com/chrysopoet/workroom)'s, and is created and managed with the `workroom` command ([ADR tgwx](../../docs/adr/2026-12-03-102438-tgwx-workspaces-and-private-data.md)). The store of a directory is found by `locate_store` of [`ledgerbook-sqlite`](../ledgerbook-sqlite/README.md).

- **A command that reads or writes runs** finds its workspace from the working directory, and holds it until it ends. Without one it stops and says to run `workroom init`, or to use `--db`. It never asks.
- **`--db FILE` or `LEDGERBOOK_DB`** choose another file and skip the workspace.
- **The messages** add what to do next, in the words of the command line. The libraries' errors do not.

## Behaviour

- **`--json`** is on every command that prints data. Text is for people and may change; numbers are rounded to three decimals in text and exact in JSON. `ledgerbook schema` is the reference for the JSON.
- **Streams:** results go to standard output; prompts, progress and errors to standard error.
- **An error** is one line, `ledgerbook: <message>`, or with `--json` an object with a stable `code` and a `message`, and, for a name that is not there, `known`: the names that are. Callers match the `code`. The codes are listed by `ledgerbook schema`. A usage error keeps the words of the argument parser, so it names the argument that is missing or wrong.
- **Exit codes:** 0 done; 1 failed for a reason outside the request (a disk, a program it started); 2 the request was wrong or refused; 3 the measurement said no: `compare --require-better` found that the verdict did not name that group, or `--require-not-worse` that it named the other one (beyond `--tolerance`, ADR 2etn), or `summary --require-passed`, `--require-one-value` or `--require-median-at-most` (ADR 2etn) found that what it required did not hold (ADR j3at); 130 interrupted; 141 output closed.
- **No command asks a question,** so a command behaves the same in a terminal and in a script.
- **Ctrl-C** during `run` or `spec run` stops the programs they started, keeps the runs already recorded, and exits 130. Killing `ledgerbook` outright cannot clean up.

## Test

End-to-end tests run the real binary against real files. They check the exit codes, the standard output and the `--json` shape of each command, check every JSON output against the schema, check that each command in the `--help` start-here text parses, and compare the whole `schema` document with a stored snapshot (`UPDATE_SNAPSHOTS=1` writes it after an intended change). A test reads each component's manifest and fails when a component depends on one it must not. Security tests pass a secret as an argument and check that no output and no byte of the database holds it, and check the modes of the data directories and the store file. Tests of `list` check its limit. A test runs the Use example of the main README; its `workroom init` line is done through workroom's library, because workroom's command is not built here. A test checks that a running `spec run` holds its workspace.
