+++
id = "chrysopoet/ledgerbook/dz8c"
area = "interfaces"
needs = ["chrysopoet/ledgerbook/bdbx"]

[[claim]]
id = "c1"
text = "A run with no command exits 2 with no_command"
check = "test crates/ledgerbook-cli/tests/record_and_list.rs::run_without_a_command_exits_2"

[[claim]]
id = "c2"
text = "A command that cannot be started exits 1 with command_not_started"
check = "test crates/ledgerbook-cli/tests/record_and_list.rs::run_of_a_missing_program_exits_1_with_its_own_code"

[[claim]]
id = "c3"
text = "A failed command exits 1 with command_failed and stores nothing"
check = "test crates/ledgerbook-cli/tests/record_and_list.rs::run_stores_nothing_when_the_command_fails_and_exits_1"

[[claim]]
id = "c4"
text = "Output that is not a run exits 1 with command_output_invalid and stores nothing"
check = "test crates/ledgerbook-cli/tests/record_and_list.rs::run_refuses_output_that_is_not_a_run_and_stores_nothing"

[[claim]]
id = "c5"
text = "The grid is every combination of the parameters, in the order the lists are given"
check = "test crates/ledgerbook-spec/tests/spec.rs::the_grid_is_every_combination_in_grid_order"

[[claim]]
id = "c6"
text = "A grid over the limit is refused before it is built"
check = "test crates/ledgerbook-spec/tests/spec.rs::a_grid_over_the_limit_is_refused_before_it_is_built"

[[claim]]
id = "c7"
text = "Each cell runs its warm-up runs unrecorded, then records only its repeats"
check = "test crates/ledgerbook-runner/tests/runner/core.rs::each_cell_runs_its_warmup_then_its_repeats_and_only_the_repeats_are_recorded"

[[claim]]
id = "c8"
text = "A failed run is recorded as not completed, with its wall time"
check = "test crates/ledgerbook-runner/tests/runner/core.rs::a_failed_run_is_recorded_as_not_completed_with_its_time"

[[claim]]
id = "c9"
text = "The spec identity is the SHA-256 of the spec file's bytes"
check = "test crates/ledgerbook-spec/tests/spec.rs::the_hash_identifies_the_bytes"

[[claim]]
id = "c10"
text = "Each observe entry's pointer finds a value of its kind, or the run does not pass"
check = "test crates/ledgerbook-runner/tests/runner/copies_observe.rs::observe_entries_read_the_commands_json_as_observations"

[[claim]]
id = "c11"
text = "A renamed field fails the run rather than leaving a gap"
check = "test crates/ledgerbook-cli/tests/spec.rs::a_spec_with_observe_alone_reads_the_commands_json_and_fails_on_a_renamed_field"

[[claim]]
id = "c12"
text = "Pointers are read from any JSON, and an invalid entry is refused"
check = "test crates/ledgerbook-spec/tests/spec.rs::observations_are_read_from_any_json_by_their_pointers"

[[claim]]
id = "c13"
text = "A run passes only when an entry's equals value is found; a mismatch names the pointer, found value and required value"
check = "test crates/ledgerbook-runner/tests/runner/copies_observe.rs::a_run_whose_equals_value_differs_is_not_completed_and_says_what_it_must_be"

[[claim]]
id = "c14"
text = "equals must be of the entry's kind and is checked against the output"
check = "test crates/ledgerbook-spec/tests/spec.rs::an_equals_value_must_be_of_the_entrys_kind_and_is_checked_against_the_output"

[[claim]]
id = "c15"
text = "output = \"none\" passes on exit 0 and records only what the runner measures"
check = "test crates/ledgerbook-runner/tests/runner/copies_observe.rs::with_output_none_a_command_that_prints_nothing_or_text_passes_with_what_the_runner_records"

[[claim]]
id = "c16"
text = "output = \"none\" with a non-zero exit does not pass and names the exit code"
check = "test crates/ledgerbook-runner/tests/runner/copies_observe.rs::with_output_none_a_command_that_exits_1_does_not_pass_and_names_its_exit_code"

[[claim]]
id = "c17"
text = "output = \"none\" is refused with observe"
check = "test crates/ledgerbook-spec/tests/spec.rs::output_none_is_refused_with_observe_by_the_parser_and_the_schema"

[[claim]]
id = "c18"
text = "output = \"lines\" records each JSON line as one run, and a line that is not a run does not pass"
check = "test crates/ledgerbook-runner/tests/runner/workflow_lines.rs::a_line_that_is_not_a_run_does_not_pass_and_names_its_number_and_the_next_are_read"

[[claim]]
id = "c19"
text = "Each line is recorded as it is read, so an interrupted command keeps its earlier runs"
check = "test crates/ledgerbook-runner/tests/runner/workflow_lines.rs::each_line_is_recorded_as_a_run_as_soon_as_it_is_read"

[[claim]]
id = "c20"
text = "A failed execution keeps its runs and adds one that did not pass"
check = "test crates/ledgerbook-runner/tests/runner/workflow_lines.rs::a_failed_execution_keeps_its_runs_and_adds_one_that_did_not_pass"

[[claim]]
id = "c21"
text = "output = \"lines\" is refused with copies, a service of lifetime run, http or a prediction, and read with a service of lifetime cell"
check = "test crates/ledgerbook-cli/tests/spec.rs::spec_check_refuses_lines_with_copies_a_run_service_http_or_a_prediction"

[[claim]]
id = "c22"
text = "A cell's copies run at the same time, and one run is recorded per repetition"
check = "test crates/ledgerbook-runner/tests/runner/copies_observe.rs::copies_run_at_the_same_time_and_one_run_is_recorded_per_repetition"

[[claim]]
id = "c23"
text = "A number that some copies left out or gave in another unit is not combined"
check = "test crates/ledgerbook-runner/tests/runner/copies_observe.rs::a_number_some_copies_left_out_or_gave_in_another_unit_is_not_combined"

[[claim]]
id = "c24"
text = "A failing copy fails the run, and the others are still combined"
check = "test crates/ledgerbook-runner/tests/runner/copies_observe.rs::a_copy_that_fails_fails_the_run_and_the_others_are_still_combined"

[[claim]]
id = "c25"
text = "copies outside 1 to 64, or not a whole number, is refused"
check = "test crates/ledgerbook-spec/tests/spec.rs::copies_outside_1_to_64_or_not_whole_are_refused"

[[claim]]
id = "c26"
text = "copies with a service, request or prediction is refused"
check = "test crates/ledgerbook-spec/tests/spec.rs::copies_refuse_a_service_a_request_and_a_prediction"

[[claim]]
id = "c27"
text = "An optional recorded_at_ms is kept as the run's own time in show output"
check = "test crates/ledgerbook-cli/tests/record_and_list.rs::a_run_measured_earlier_is_recorded_with_its_own_time"

[[claim]]
id = "c28"
text = "The reader refuses times that are not whole milliseconds since 1970"
check = "test crates/ledgerbook-json/src/lib.rs::a_time_that_is_not_whole_milliseconds_since_1970_is_refused"

[[claim]]
id = "c29"
text = "The schema refuses every time the reader refuses"
check = "test crates/ledgerbook-json/tests/properties.rs::the_schema_refuses_a_time_the_reader_refuses"

[[claim]]
id = "c30"
text = "With a service of lifetime cell, the runs of a lines command are recorded after the service stops, each with its peak memory"
check = "test crates/ledgerbook-runner/tests/runner/services.rs::lines_with_a_cell_service_are_kept_after_it_stops_with_its_peak_memory"

[[claim]]
id = "c31"
text = "A lines command with no service records each run as its line is read"
check = "test crates/ledgerbook-runner/tests/runner/workflow_lines.rs::each_line_is_recorded_as_a_run_as_soon_as_it_is_read"
+++
# Spec and runner: a TOML grid of commands, and how their output is read

## Context

[ADR bdbx](2026-12-03-095415-bdbx-ledgerbook-product.md) sets out two layers above recording: a command adapter, where a measurement is a command plus how to read its output, and a spec, where a declarative file names the command, a grid of parameters, the repetitions and warm-up runs. Without them each measurement still needs its own loop.

Two ways to read a command's output were considered: patterns per observation (a regex with named groups), or JSON on standard output. Backward compatibility with existing scripts is not a requirement for now. A spec is a file people edit, and a spec run must not wait for ever on a command, so every run has a time limit.

Tools that already print JSON of their own, and tools that run many cases in one process, still need a wrapper unless a spec can read their output as it is. A command that prints nothing a spec reads still has a time, a peak memory and an exit code to record.

## Current State

### `ledgerbook run`: one command, one run

- **Output is JSON.** The command prints one run on standard output, in the form `record` takes ([ADR bdbx](2026-12-03-095415-bdbx-ledgerbook-product.md) layer 1). The adapter reads it with the same parser as `record`. There is one way to describe an observation, not two.
- **Command shape:** `ledgerbook run [--condition KEY=VALUE]... -- COMMAND [ARGS]...`. The command is started directly, with no shell, so its arguments are exactly those given.
- **Its own crate:** `ledgerbook-run`, the command adapter. It depends on `ledgerbook` and `ledgerbook-json`. The CLI calls it; it does not depend on the CLI. Programs are started through sequester's `Program` port ([ADR 23x5](2026-12-03-153149-23x5-services-observers-and-predictions.md)), so tests use a fake that can fail on demand (not started, exits with an error, prints bad output).
- **Conditions:** the condition `command` is the program only, never its arguments ([ADR tgwx](2026-12-03-102438-tgwx-workspaces-and-private-data.md)). Conditions from the output override it, then `--condition` flags override both.
- **Standard error of the command** goes to ledgerbook's standard error. Standard input is empty.
- **Nothing is recorded on failure.** The store is opened only after the command succeeds, so a failed run leaves no partial data.
- **No timing or pass or fail here.** A run made by `run` records what the command printed. Wall time, memory and pass or fail are what the runner records for a spec.
- **A run may give its measured time.** The run input has an optional `recorded_at_ms`: the time the run was measured, in whole milliseconds since 1970, not negative. Without it, or with `null`, the run is stamped with the time it is recorded. It is the same field as the stored run's, and it applies wherever a run is read: `record`, and the output of a command that `run` or `spec run` starts. A failed attempt that the runner makes itself is stamped by the runner's clock. The parser and the schema check it the same way, so a result measured earlier keeps its date and its order.

### The spec

A spec is a TOML file. Example:

```toml
spec = 1                       # the format version; required
measurement = "cold-load"      # required; a name
command = ["./bench.sh", "--model", "{model}", "--context", "{context}"]   # argv, no shell; required unless a [service] or every [[cell]] has one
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
- **Grid.** The cartesian product of the parameter lists, in the order the lists are given. Parameters are visited in name order. Values may be strings, integers, floats or booleans. Refuse grids above 1,000 cells before expansion. In the [grid audit](../../measurements/grid/README.md), 475 project specs validated, the largest had 475 cells and none were refused for size. Keep the existing limit to preserve compatibility and catch accidental expansion. Repeats and command duration still require separate budgeting.
- **Conditions.** Each grid parameter is recorded as a condition with its name and value, next to the static `conditions`. A name in both is refused. The machine conditions (operating system, architecture, ledgerbook version) are added as they are for `record`, with the further machine and source conditions of [ADR yufv](2026-12-06-150927-yufv-measurement-workflow-and-discovery.md).
- **Command line.** `command` is started directly, with no shell, as in `run`.
- **Spec identity.** Each run records the condition `spec_sha256` (the SHA-256 of the spec file's bytes) and `spec_version`. A changed spec is never mistaken for the old one.
- **Time limit.** Every run has the spec's `timeout`. A run that exceeds it is stopped and recorded as failed.
- **Schema.** `ledgerbook schema` describes the spec (`input.spec`). Tests check that the schema and the parser accept and refuse the same specs for every one-field change. The schema does not express rules that depend on more than one field (placeholders, name clashes, the cell limit); its description says so, and the parser checks them.

### The runner

For each cell, in the order the spec's `order` gives (cell by cell by default, [ADR yufv](2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)): run `warmup` times and record nothing, then run `repeat` times, each run recorded as it finishes, so an interruption keeps the runs finished so far.

**Every recorded run carries these observations from the runner,** beside the memory and request figures of [ADR 23x5](2026-12-03-153149-23x5-services-observers-and-predictions.md):
- `wall_time`: number, `ms`, lower is better, the time from start to exit.
- `completed`: flag, true when the command exited with 0 within the time limit and its output was read as the spec says. A store written before the rename holds the same flag as `passed`; its records are not edited.

- **A failed run is still recorded,** with `completed` false and `wall_time` set (exit code not 0, a time limit, output that cannot be read). Its observations from the output are absent. The reason goes to standard error. A spec exists to count failures, so this differs from `ledgerbook run`, which records nothing on failure.
- **A run that cannot be started at all** (the program is not found) stops the spec with exit 1. Nothing is recorded for that run, and the runs recorded before it stay.
- **Groups.** An explicit `group` template wins. Otherwise join grid values in name order with `_`. A cell with no parameters uses the measurement name, so repeated runs contribute to one summary group. Existing records keep their groups. A group must be a valid name, so invalid defaults require an explicit `group` before anything runs.
- **Conditions of a run,** in order of precedence: the output's conditions, the machine's, the spec's `conditions` and the grid values, then `command`, `spec_sha256` and `spec_version`, which the runner sets. The runner also sets the conditions of [ADR 23x5](2026-12-03-153149-23x5-services-observers-and-predictions.md) and [ADR yufv](2026-12-06-150927-yufv-measurement-workflow-and-discovery.md), such as `service`, `batch` and `order`. The output's measurement and group are ignored: the spec names them.
- **Exit status.** `spec run` exits 0 when every cell has run to its end, even when runs did not pass: the counts in its output say how many did. A command that cannot start exits 1. A spec error exits 2.
- **Crates.** `ledgerbook-spec` parses and validates a spec, expands the grid and fills placeholders, depends on `ledgerbook` only, and is pure, so tests need no process or store. `ledgerbook-runner` runs the cells through the `Program` port and records through the `RunStore` port; nothing in it depends on the CLI. The CLI adds `ledgerbook spec check FILE` (validates and lists the cells, runs nothing) and `ledgerbook spec run FILE`.

### How the output of a command is read

A spec reads its command's standard output in one of four ways.

- **A run** (the default, `output = "one"`): the command prints a run, as for `run`.
- **`[[observe]]` entries:** the output is any JSON document, and each entry reads one value.
  - Each entry has `name` (the observation recorded; a valid name, unique, and neither an observation the runner records nor a prediction's name) and `pointer` (a JSON Pointer, [RFC 6901](https://www.rfc-editor.org/rfc/rfc6901), into the output; no placeholders, since what a field is called does not change from cell to cell). `kind` is `number`, `flag` or `text`, default `number`. `unit` is required for a number and refused for a flag or text. `better` is `lower`, `higher` or `none` (default `none`), refused for a flag or text.
  - A JSON number is recorded as a number, `true` or `false` as a flag, a string as text.
  - **`equals`** names the value the pointer must find, of the entry's kind: a number for a number, `true` or `false` for a flag, a string for text. A number is compared as a number, so `0` and `0.0` are the same. Without `equals`, any value of the kind passes.
  - **A run passes** only when the command exits 0 in time, its output is JSON, every pointer finds a value of its entry's kind, and every `equals` finds its value. Otherwise the run is recorded as not completed, and the reason names each pointer that found nothing, found another kind, or found a value other than the one it must be (`'/status' is 1 where observe 'status' must be 0`). A field that a tool renamed is a failure, never a gap. A program that reports its own failure as a field is a failed run.
  - `spec check` refuses an invalid entry with `spec_invalid`, the detail naming the entry: a pointer that is not valid RFC 6901, a duplicate or reserved name, a unit or direction on a flag or text, a number without a unit, an `equals` of another kind.
  - The pointer lookup is in `ledgerbook-spec`, so a product that uses the libraries reads the same entries. No dependency is added.
- **`output = "lines"`: many runs from one command.** The command prints JSON Lines: one JSON document on each non-empty line.
  - Each line is read as the output would be read (a run, or any JSON read by the `[[observe]]` entries) and recorded as one run of the cell, with the cell's group and conditions. A line's `recorded_at_ms` is the time the line was read, unless the line gives its own.
  - **A line is recorded when it is read,** so a command that is interrupted, killed or timed out keeps the runs it had printed.
  - A line that is not valid JSON is recorded as a run that did not pass, naming the line's number, and the lines after it are still read.
  - **A failed execution is never a gap.** When the command exits with a code other than 0, or runs past its time limit, one more run is recorded as not completed, with the reason. The runs before it stay.
  - `repeat` and `warmup` count executions of the command. Lines of a warm-up execution are not recorded. `prepare` and `cleanup` run once for each execution, not for each line.
  - The process's own time and memory are not recorded for a line, since they are not true of one of its runs. A command that wants a time for each run prints it as an observation of its own.
  - **Limits:** 10,000 lines for each execution, and a line of at most 1 MiB. A command that goes past either stops being read and gets the run that did not pass, with the limit named. The limits are in `schema`.
  - `spec check` refuses `"lines"` with `copies`, a `service` of lifetime `run`, `http` or a `[[prediction]]` (`spec_invalid`, naming both), since each of those gives meaning to one execution, one run. A `service` of lifetime `cell` serves every line of its cell, so its lines are the cell's runs; each is recorded once the service has stopped, with its peak memory (ADR 23x5).
  - The runner reads the lines, so a product that uses the libraries gets the same runs. A parser of another program's output never panics on any bytes.
- **`output = "none"`: the output is not read.** It is discarded as it comes, so a command that prints a great deal holds no memory.
  - A run passes when the command exits 0 within its time limit. It holds what the runner records: `wall_time`, `peak_memory` and `completed`, with copies their combined forms, and the timings of an `http` request when the spec has one.
  - A run that does not pass gives its reason: its exit code, its time limit or a signal.
  - `spec check` refuses `"none"` with `[[observe]]` (`spec_invalid`, naming both): the entries would read an output that is not read. Copies, a service, `http` and a `[[prediction]]` of a recorded observation are allowed. `spec check`'s text says the runs record only what the runner measures.

Without `[[observe]]`, `"lines"` or `"none"`, nothing changes: the command prints a run. A command that prints both a run and other JSON must choose one form per spec. `schema` describes `output` and `[[observe]]`, and `ledgerbook-spec` reads them.

### Concurrent copies, recorded as one run

- **A spec may name `copies`,** a whole number from 1 to 64. It is either a number in the spec, or a grid parameter named `copies` whose values are whole numbers in that range. Both at once is refused with `spec_invalid`. A spec without `copies` behaves as without it.
- **A cell's copies start together.** For each repetition the runner starts `copies` processes of `command`, the same argv, through the `Program` port, each on a thread of its own, released at the same moment, and waits until every one has ended or the spec's `timeout` passes. At the timeout each copy that is still running is stopped, with everything it started.
- **A copy is read as a command is read,** with `[[observe]]` too. It passes when it exits 0 in time and its output reads as the spec says; otherwise it fails, and the reason goes to standard error.
- **One run is recorded per repetition, not per copy.** It records:
  - `wall_time`: from releasing the copies until the last one ended, in `ms`, lower is better.
  - `copy_time_median` and `copy_time_max`: the median and the largest of the copies' times, in `ms`, lower is better. A copy's time is the one the runner measured, from its start until it ended.
  - `copies_passed`: how many copies completed, in `copies`, higher is better.
  - `completed`: true only when every copy completed.
  - For each number observation that every copy that passed gave, with one unit among them: `NAME_median`, `NAME_max` and `NAME_sum`, in that unit, with the direction the copies gave. A copy's text, flag and predicted observations are not recorded, nor a number that some copies left out or gave in another unit, so a run never mixes what the copies measured differently.
- **`copies` is a condition** of every run of a spec that names it, so N = 1 against N = 4 is one `compare` of two groups.
- **A spec with `copies` refuses** a `service`, `http` and `prediction` with `spec_invalid`: each would need its own rule for several copies, and no measurement needs one.
- **`peak_memory` is not recorded with `copies`,** since one process's memory does not stand for the copies. `schema` lists each observation and says whether it is recorded with `copies`, without it, or both.
- **The memory of a copy** is the figure its own command prints, where it is held. Only the copy knows the memory of the helpers it started and has already waited for.

### Errors

Each has its own code. Exit 1 is for a program the measurement depends on that failed (principle 0005), exit 2 for a request that was wrong.

- `no_command` (exit 2): no command given to `run`.
- `command_not_started` (exit 1): the program could not be started, for example it is not installed.
- `command_failed` (exit 1): the command exited with a failure status, or was killed by a signal.
- `command_output_invalid` (exit 1): the command's output is not a valid run. The detail of the parse error is kept for people.
- `spec_unreadable` (exit 2): the file cannot be read.
- `spec_placeholder` (exit 2): a placeholder names no grid parameter.
- `spec_invalid` (exit 2): the TOML is malformed, or a field is missing, of the wrong type, out of range, or in a combination that is refused. The detail names the field.
- `spec_too_large` (exit 2): the grid has more than 1000 cells.
- `spec_name_clash` (exit 2): a grid parameter and a static condition have the same name.

## Consequences

**Positive**
- A measurement is a file. Repeated work is not rewritten as a loop. Every run is tied to the spec that made it.
- A measurement that prints a run needs no storage code. A tool with JSON output, a tool that runs many cases in one model load, or a command that prints nothing is measured with a spec alone, with no wrapper to write, keep or test.
- Failures are counted, so a grid that fails is visible in `summary` and `compare`. A command that crashes in the middle keeps what it had printed.
- The tool's field names are in one place, the spec, and a change to them fails the run that reads them.
- N workloads at once is one spec, with no loop of the user's own, and `summary` and `compare` apply unchanged.
- A result measured earlier keeps its date and its order.

**Negative**
- A script that prints text needs a small wrapper, or `output = "none"`, until it prints JSON.
- A time limit must be chosen for every spec, which is a small burden and the point of it.
- A broken command fills the store with failed runs. `spec check` and the group summary show them.
- A spec depends on the shape of another program's output. That shape is the program's interface, versioned with it.
- A run's time can come from outside, so the newest run is the one measured last, not always the one recorded last.
- A many-run command has no wall time or peak memory in the store. A measurement that needs them for the whole command keeps a second spec with `output = "one"`. A spec with `"lines"` cannot also use copies, a service of lifetime `run`, `http` or predictions; with a service of lifetime `cell` its lines are the cell's runs.
- A command given `"none"` by mistake, when it does print a run, loses its observations without an error.
- `NAME_sum` of memory peaks is an upper bound of the memory held at one time: each copy's peak is exact, but the peaks need not coincide. A copy that cannot print a run needs a wrapper that does.

## Alternatives considered

- **Patterns per observation** (a regex with named groups). Existing scripts work unchanged, but it needs a second parser and a rule for each unit. Rejected: two ways to say one thing. **Both formats** was rejected for the same reason.
- **Piping only, with no `run`.** Starting, failure handling and the command condition are then written in every script. Rejected.
- **A JSON spec.** Harder to write and to comment. Rejected by the user.
- **Failed runs not recorded.** A pass rate could not be measured. Rejected.
- **The flag named `passed`.** It says what the run did, not whether the case passed: a command that exits 0 is not a pass of the case, so the name is `completed`. Stores written under `passed` keep it and are not edited. Rejected for new runs.
- **A shell string as the command.** Quoting differs between systems. Rejected.
- **Keep the time as a condition,** or **a flag on `record` only.** A time in conditions makes every run's conditions differ, and an import of many lines would start `record` once per line. Rejected.
- **A wrapper script per tool,** or **a shell wrapper that prints a run.** One script to keep and test for each tool, with the tool's names copied into it, and a shell's start in every run. Rejected.
- **A query language** (jq, JSONPath) for `[[observe]]`. A pointer names one field exactly, which is all a measurement needs. A computed value is the measured program's to print. Rejected.
- **Both a run and `[[observe]]` from the same output.** Two ways to read one output. Rejected.
- **A separate `[[expect]]` table, or a pass condition as an expression** (`/status == 0`). It would repeat the pointer and the kind of an entry, or add a small language to keep, test and document. Rejected.
- **An empty output as a run with no observations, under `"one"`.** A command that should print a run and prints nothing would pass silently. Rejected. **The name `"ignored"`** for `"none"`: the other values name what the output holds. Rejected.
- **One run for each tool start, by a grid over the case and the repeat.** It starts the tool, and loads its model, once for each run. Rejected.
- **The tool records its runs through ledgerbook's libraries.** The tool would own the group, the conditions and the batch, which the spec owns. Rejected for this.
- **A shell loop in the command** (`sh -c '… & … wait'`). It is the measurement loop the principles forbid, and its timing is the shell's. Rejected.
- **The runner reads the copies' process groups, or samples their memory.** It reads only the processes still running at the end, and a copy has reaped its helpers by then; sampling misses a peak between samples. Rejected.
- **One run per copy.** The repetition that copies shared would be lost, and `compare` would read N runs of one moment as N independent runs. Rejected.
- **Starting the copies as a service.** A service is one process, ended with the command. Rejected.
