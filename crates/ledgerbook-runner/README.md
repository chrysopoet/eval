# ledgerbook-runner

The runner: it runs every cell of a [spec](../ledgerbook-spec/README.md), reads the run each command prints, and records it. It depends on [`ledgerbook`](../ledgerbook/README.md), [`ledgerbook-json`](../ledgerbook-json/README.md), [`ledgerbook-run`](../ledgerbook-run/README.md), [`ledgerbook-spec`](../ledgerbook-spec/README.md) and the core of [sequester](https://github.com/chrysopoet/sequester), and on `serde_json` to read a predictor's output. It depends on no process, network or storage technology ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)).

## What a run does

For each cell, in grid order: the warm-up runs (nothing is recorded), then the recorded runs. Each recorded run is stored as soon as it ends, so an interruption keeps the runs before it. `run_cells` does the same for the cells named by its `names` (every cell when it is empty): a name no cell has is refused before anything runs, and each chosen cell keeps its grid position, which its runs record as `cell`.

A run is, in order: its predictors, its service (with `lifetime = "run"`), its command, its request, the stop of its service, and its record ([ADR 23x5](../../docs/adr/2026-12-03-153149-23x5-services-observers-and-predictions.md)). A request with `body_file` reads the file when it is sent, relative to the current folder, up to `MAX_BODY_FILE` (64 MiB), and sends its bytes as they are. A spec without a command skips the command: the request is sent once the service is ready. With `[[observe]]` entries, the command's output is read by `read_observations` of the spec, as any JSON document, and each entry's value is recorded where a printed run's observations would be; the output gives no conditions ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)).

With `output = "lines"` ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)), the command runs through `Program::execute_streaming`, and each line sequester hands over is split by `LineReader` of [`ledgerbook-run`](../ledgerbook-run/README.md), read as a command's output is read, and recorded as a run at once, stamped with the time it was read unless it gives its own (with a `[service]` of lifetime `cell`, once the service has stopped, so each carries its peak memory); a line that is not a run is recorded as one that did not complete, naming its number. An execution that exits other than 0 or is stopped at its limit, a limit of `ledgerbook-spec` passed, an output with no line, and a `prepare` or `cleanup` that fails each add one run that did not complete. An interruption keeps the runs recorded. A last line with no newline is read only from a command that ended by itself. Such runs have no `wall_time` or `peak_memory`. Warm-up lines are not recorded.

With `output = "none"` ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)), the command is started with sequester's `Stdout::Discard`, so its output is never read or held, and a run that exits 0 in time passes with only what the runner records: `wall_time`, `peak_memory`, `completed`, an `http` request's timings, and on macOS `tree_peak_footprint` ([ADR 23x5](../../docs/adr/2026-12-03-153149-23x5-services-observers-and-predictions.md)).

A run fails when the command exits with a code other than 0, is stopped at its time limit, prints something that is not a run (with `[[observe]]`: output that is not JSON, or a pointer that finds nothing or a value of another kind; the reason names each such pointer), or uses an observation name the runner records or a prediction's name; when the service is not ready; when the body file cannot be read or is over the limit; when the request answers outside 2xx; or when a predictor fails. A run that fails is recorded too, with `completed` false. `summary` and `compare` leave a failed run out of every observation but `completed` unless `--include-failed` is given ([ADR j3at](../../docs/adr/2026-12-03-153149-j3at-summary-and-compare.md)).

## Untimed steps, order and batches

- **`setup`** runs once before the first run; **`prepare`** before every run, warm-up runs included; **`cleanup`** after every run, completed or not. None is timed, and each gets the spec's `env` ([ADR yufv](../../docs/adr/2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)).
- **A failing `setup`**, a failing command of `conditions_from`, or a file of `digests` that cannot be read is `RunnerError::SetupFailed`, before anything is recorded. A failing `prepare` skips the command, and the run is recorded as not completed; a failing `cleanup` makes the run not complete.
- **Order:** with `order = "cells"` each cell's runs come together, as before; otherwise warm-up rounds and then recorded rounds, by `ledgerbook::workflow::run_order`.
- **Every run records** `batch` (the caller's `Runner::batch`), `order`, `order_seed` when shuffled, `git_commit` and `git_dirty` when the spec's folder (`Runner::spec_dir`) is in a git repository, and the spec's `conditions_from` and `digests`.

## Observations

`ledgerbook schema` lists, under `observations`, what the runner records with every run: each name, its unit, its direction, when it is recorded, `os`, the only system it is recorded on when it is not every system (`service_peak_footprint`: `macos`), and `copies`, whether a spec with copies records it (`with`), one without (`without`), or both. The list is the table `RECORDED`, and a test keeps it equal to what a run records, with copies and without ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md), [ADR 23x5](../../docs/adr/2026-12-03-153149-23x5-services-observers-and-predictions.md)). It also lists, under `combined`, the table `COMBINED`: the suffixes of the copies' numbers, combined (below).

The run's own observations come first. They may not use these names. `completed` is false, and the run is recorded all the same, when the command fails. Each prediction comes last.

## Predictions

Each `[[prediction]]` runs its predictor through the `Program` port before each run, warm-up runs included, with the spec's time limit. The number at its JSON Pointer is recorded as a `predicted` observation, paired with the run's value of `of`, in the unit of `of` (memory units are converted by the core's `unit::convert`).

- **A predictor that fails** (cannot be started, exits with a failure, is stopped at the limit, prints no JSON, or has no number at the pointer) fails the run: it is recorded with `completed` false and without that prediction. What was measured is kept. The reason goes to standard error. Only an interruption stops the spec.
- **When `of` has no value in the run,** the prediction is not recorded.
- **`check(spec)`** refuses, before anything runs, an `[[observe]]` entry whose name the runner records (with copies, or whose combined names are the runner's or too long), and a prediction whose name the runner records, whose `of` is not a number or is never recorded by this spec's runs on this system (`Recorded::recorded_by`: `in_spec` and `os` of the table, so a prediction of `service_peak_footprint` is refused off macOS), or whose unit does not convert to that of `of`. An `of` that names an `[[observe]]` entry is checked against its kind and unit; with `[[observe]]`, an `of` that is neither the runner's nor an entry is refused. An `of` the command prints is checked when it prints it; a unit that does not convert, or a value that is not a number, then stops the spec with a spec error.
- **The predictor** is recorded as the condition `prediction.NAME`, as written, with the grid values filled in.

## Copies

With `copies` ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)), each run, warm-up runs included, starts that many copies of the command, the same argv, through `Program::execute`, each on a thread of its own, held at a gate and released together. Each copy has the spec's time limit, at which sequester stops it with everything it started. A copy is read as a command is read, with or without `[[observe]]`. One run is recorded for them:

| Observation | Is |
|---|---|
| `wall_time` | From releasing the copies until the last one ended, in `ms` |
| `completed` | True only when every copy completed |
| `copy_time_median`, `copy_time_max` | The median and the largest of every copy's time, in `ms`, as the port measured it |
| `copies_passed` | How many copies completed, in `copies`, higher is better |
| `NAME_median`, `NAME_max`, `NAME_sum` | For each number every passing copy gave in one unit and with one direction, in that unit and direction, in the order the first passing copy gave them. Recorded first, where a command's observations are |

- **Not recorded:** `peak_memory`; a copy's flags, texts and predictions; a number that some passing copies left out or gave in another unit or direction; the conditions a copy's run printed.
- **A copy that fails** fails the run; its reason, `copy I of N: …`, goes to standard error, and the copies that passed are still combined.
- **A copy that cannot be started** stops the spec, as a command does; an interruption stops it too. Nothing is recorded for that run.
- **A copy's output may not use** a name the runner records, nor one whose `NAME_median`, `NAME_max` or `NAME_sum` is the runner's or is longer than a name may be. `check(spec)` refuses the same of an `[[observe]]` number before anything runs.

## Conditions

In order of precedence: the command's output (none with `[[observe]]` or copies), the machine's, the spec's and the grid's (with `copies`, the condition `copies`), then `command`, `service`, `http_body_file`, `prediction.NAME`, `spec_sha256` and `spec_version`, which the runner sets. `command`, `service` and `prediction.NAME` are the spec's commands as written, with the grid values filled in; a spec without a command has no `command`. `http_body_file` is the path of the request's body file, with the grid values filled in; its contents are never recorded.

## Services

With a `[service]` the runner starts it, polls its `ready` URL until it answers 2xx, runs the command while it is up, sends the `http` request, and stops it ([ADR 23x5](../../docs/adr/2026-12-03-153149-23x5-services-observers-and-predictions.md)). With `lifetime = "cell"` this is once per cell, with `"run"` around every run. The service is stopped on every way out of a cell, because dropping it stops it.

- **With any `lifetime`,** stopping the service gives its peak memory, recorded as `service_peak_memory`, whether the run passed or not; with a cell lifetime every run of the cell records the same peak, read when the cell's service stops. When sequester gives no figure, as it may on Windows once the service has ended, none is recorded ([ADR 23x5](../../docs/adr/2026-12-03-153149-23x5-services-observers-and-predictions.md)). On macOS it also gives the service's peak footprint, recorded as `service_peak_footprint`; on other systems the port gives none, and none is recorded. A memory that cannot be read stops the spec, as a service that cannot be started does.

- **It exits, or is not ready in time:** the runs it was for are recorded as not completed, with only `completed` (and `service_peak_memory` and, on macOS, `service_peak_footprint`, as the service gave them), and the spec goes on to the next cell.
- **Its program cannot be started:** the spec stops, and the runs before it stay.

## Use as a library

The runner is composed by the program that uses it: it takes the ports, the clock, the machine's conditions and the spec's hash. The working example, with the real adapters, is in [`ledgerbook-consumer`](../ledgerbook-consumer/README.md), and the command builds the same thing in `spec run`.

## Ports

| Port | Is | Implemented by |
|---|---|---|
| `Program` | Starting programs and services, and waiting until a service is ready (`wait_ready`, with the `ready` URL as the probe). sequester's. The runner takes it as `Sync`, because the threads of a run's copies share it | sequester's `sequester-process` ([ADR 23x5](../../docs/adr/2026-12-03-153149-23x5-services-observers-and-predictions.md)) |
| `HttpClient` | One timed request (`Request`: a method, a URL and a body of bytes with its content type). Defined here | [`ledgerbook-http`](../ledgerbook-http/README.md) |
| `RunStore` | Storing runs | [`ledgerbook-sqlite`](../ledgerbook-sqlite/README.md) |

The caller also passes the clock, the machine's conditions, the spec's hash, how long to wait between readiness requests, and a function that says whether the user interrupted.

## Test

Tests use fakes for all three ports. The fake program logs predictors, starts, runs and stops in order, and a fake HTTP port logs its requests into the same log, so the tests check the order of a run, when a service is started and stopped, each way a predictor fails, the pairing and conversion of predictions, a run without a command, the footprint only when the port gives it, the memory with either lifetime, a body file read with its placeholders, its path recorded, and a missing or oversized file failing the run, the values of `[[observe]]` entries and each way they fail, and copies: that they run at once (a fake program whose executions wait for each other records the most at once), what one run of them records against the tables, a failing copy, a copy that cannot start, a grid of copies, and the names a copy may not use. The fake program is shared by the copies' threads, so it keeps its log behind a mutex. The body-file tests write small (or sparse) files in the temporary folder. No test starts a process or opens a socket.
