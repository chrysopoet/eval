+++
id = "um53"
title = "Spec and runner: a TOML grid of measurements"
date = 2026-12-03
needs = ["bdbx", "jxhm", "dz8c"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "The grid is every combination of the parameters, in the order the lists are given"
check = "test crates/ledgerbook-spec/src/lib.rs::the_grid_is_every_combination_in_grid_order"

[[claims]]
id = "c2"
text = "A grid over the limit is refused before it is built"
check = "test crates/ledgerbook-spec/src/lib.rs::a_grid_over_the_limit_is_refused_before_it_is_built"

[[claims]]
id = "c3"
text = "Each cell runs its warm-up runs unrecorded, then records only its repeats"
check = "test crates/ledgerbook-runner/src/lib.rs::each_cell_runs_its_warmup_then_its_repeats_and_only_the_repeats_are_recorded"

[[claims]]
id = "c4"
text = "A failed run is recorded as not passed, with its wall time"
check = "test crates/ledgerbook-runner/src/lib.rs::a_failed_run_is_recorded_as_not_passed_with_its_time"

[[claims]]
id = "c5"
text = "The spec identity is the SHA-256 of the spec file's bytes"
check = "test crates/ledgerbook-spec/src/lib.rs::the_hash_identifies_the_bytes"
+++
# ADR um53: Spec and runner: a TOML grid of measurements

## Context

[ADR bdbx](../1-product/bdbx-ledgerbook-product.md) layer 3: a declarative spec names the command, a grid of parameters, the repetitions and warm-up runs, and the observers. The runner does what [ADR bdbx](../1-product/bdbx-ledgerbook-product.md) sets out for a spec. Layer 2 ([ADR dz8c](../2-design/dz8c-command-adapter.md)) starts one command and reads its run. Without layer 3 each measurement still needs its own loop.

Decided with the user on 2026-12-03:
- **Format: TOML.** ADR bdbx proposed it; a spec is a file people edit.
- **Every run has a time limit,** set by the spec. A run that exceeds it is stopped and recorded as failed.
- **Built-in observers in the first version: wall time and pass or fail.** Peak memory and HTTP timings come later, as their own piece. They need a different system call on each operating system.

## Decision

### The spec

A spec is a TOML file. Example:

```toml
spec = 1                       # the format version; required
measurement = "cold-load"      # required; a name
command = ["./bench.sh", "--model", "{model}", "--context", "{context}"]   # required; argv, no shell
timeout = "10m"                # required, per run: ms, s, m or h
repeat = 5                     # runs per grid cell, at least 1; required
warmup = 1                     # runs per cell that are run but not recorded; default 0
group = "{model}"              # optional; default: the cell's parameters as k=v
conditions = { cache = "cold" }  # optional; facts that hold for every run

[grid]                         # the parameters; the runner runs every combination
model = ["devstral-q3ks", "qwen-q4"]
context = [4096, 8192]
```

- **Placeholders.** `{name}` in an argument, or in `group`, is replaced by the cell's value. A name that is not in `[grid]` is refused. A literal brace is written `{{` or `}}`.
- **Grid.** The cartesian product of the parameter lists, in the order the lists are given. Parameters are visited in name order. Values may be strings, integers, floats or booleans. A grid over 1000 cells is refused, so a typo cannot start days of work.
- **Conditions.** Each grid parameter is recorded as a condition with its name and value, next to the static `conditions`. A name in both is refused. The machine conditions of [ADR dz8c](../2-design/dz8c-command-adapter.md) (operating system, architecture, ledgerbook version) are added as they are for `record`.
- **Command line.** `command` is started directly, with no shell, as in `run`.
- **Spec identity.** Each run records the condition `spec_sha256` (the SHA-256 of the spec file's bytes) and `spec_version`. A changed spec is therefore never mistaken for the old one.

### The runner

For each cell, in grid order:
1. Run `warmup` times. Nothing is recorded.
2. Run `repeat` times. Each run is recorded as it finishes, so an interruption keeps the runs finished so far.

Each run starts the command with the time limit. The runner reads the run from standard output with the command adapter's parser ([ADR dz8c](../2-design/dz8c-command-adapter.md)).

**Every recorded run carries two observations from the runner:**
- `wall_time`: number, `ms`, lower is better, the time from start to exit.
- `passed`: flag, true when the command exited with 0 within the time limit and printed a valid run.

A run that fails (exit code not 0, a time limit, output that is not a run) is still recorded, with `passed` false and `wall_time` set. Its observations from the output are absent. The reason goes to standard error. This differs from `ledgerbook run` ([ADR dz8c](../2-design/dz8c-command-adapter.md)), which records nothing on failure: a spec exists to count failures.

A run that cannot be started at all (the program is not found) stops the spec with exit 1. Nothing is recorded for that run, and the runs recorded before it stay.

**Groups.** A run's group is `group` with its placeholders filled in, or, without `group`, the cell's grid values joined by `_` in name order. A group must be a valid name, so a grid whose values make an invalid default group is refused before anything runs, and the error asks for `group`. The check is done when the spec is read, for a group without placeholders, and before the first run, for one with them.

**Exit status.** `spec run` exits 0 when every cell has run to its end, even when runs did not pass: the counts in its output say how many did. A command that cannot start exits 1, as in `run`. A spec error exits 2.

### The program port

`ledgerbook-run`'s `Program` port gains a time limit. `execute` takes a timeout and returns the standard output, the exit code (`None` for a signal or a time limit), the elapsed time, and whether the limit was reached. The system adapter kills the child when the limit passes. A time limit is never a silent wait.

### Output and the recorded run's conditions

Runs of one spec differ only in the output of their command and in the grid values, so the conditions of a run are, in order of precedence: the output's conditions, the machine's, the spec's `conditions` and the grid values, then `command`, `spec_sha256` and `spec_version`, which the runner sets. The output's measurement and group are ignored: the spec names them.

### Crates

Per [ADR bdbx](../1-product/bdbx-ledgerbook-product.md) layer 3 and the architecture principle:
- `ledgerbook-spec`: parses and validates a spec, expands the grid, and fills placeholders. Depends on `ledgerbook`, for the rules of names, and on nothing else of ledgerbook. Pure, so tests need no process or store.
- `ledgerbook-runner`: runs the cells through the `Program` port, builds the runs, and records them through the `RunStore` port. Depends on `ledgerbook`, `ledgerbook-json`, `ledgerbook-run` and `ledgerbook-spec`. Nothing in it depends on the CLI.
- The CLI adds `ledgerbook spec check FILE` (validates and lists the cells, runs nothing) and `ledgerbook spec run FILE`.

### Errors

Each has its own code, following [ADR dz8c](../2-design/dz8c-command-adapter.md):
- `spec_unreadable` (exit 2): the file cannot be read.
- `spec_placeholder` (exit 2): a placeholder names no grid parameter.
- `spec_invalid` (exit 2): the TOML is malformed, or a field is missing, of the wrong type, or out of range. The detail names the field.
- `spec_too_large` (exit 2): the grid has more than 1000 cells.
- `spec_name_clash` (exit 2): a grid parameter and a static condition have the same name.
- `command_not_started` (exit 1): as in `run`.

### Schema

The spec is input, so `ledgerbook schema` describes it too, under the key `spec`. Tests check that the schema and the parser accept and refuse the same specs for every one-field change. The schema does not express the rules that depend on more than one field: placeholders, name clashes and the cell limit. The schema's description says so, and the parser checks them.

## Consequences

**Positive**
- A measurement is a file. Repeated work is not rewritten as a loop.
- Failures are counted, so a grid that fails is visible in `summary` and `compare`.
- Every run is tied to the spec that made it.
- The runner depends on ports, so it is tested with fakes and can move to another product.

**Negative**
- The first version has two observers. Memory must wait for its own piece.
- A time limit must be chosen for every spec, which is a small burden and the point of it.
- Recording failures as runs means a broken command fills the store with failed runs. `spec check` and the group summary show them.

## Alternatives considered

- **JSON spec.** One parser, but harder to write and to comment. Rejected by the user.
- **Observers named in the spec.** Flexible, but the first version has only two, and both always apply. Deferred until a third exists.
- **Failed runs not recorded.** Cleaner store, but a pass rate could not be measured. Rejected.
- **A shell string as the command.** Easier to write, but quoting differs between systems. Rejected, as in ADR dz8c.
