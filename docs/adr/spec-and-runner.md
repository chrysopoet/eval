+++
id = "chrysopoet/ledgerbook/spec-and-runner"
area = "interfaces"
needs = ["chrysopoet/ledgerbook/store-and-workspaces"]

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

[[claim]]
id = "c32"
text = "spec run --cell NAME runs only the named cell, with its whole grid of warm-up and recorded runs, and records its runs with the cell's grid position"
check = "test crates/ledgerbook-cli/tests/spec.rs::spec_run_with_a_cell_records_only_that_cells_runs"

[[claim]]
id = "c33"
text = "spec check --cell NAME lists only the named cells, with their grid positions, and counts only their recorded runs"
check = "test crates/ledgerbook-cli/tests/spec.rs::spec_check_with_a_cell_lists_only_that_cell"

[[claim]]
id = "c34"
text = "a name no cell has is refused with exit 2 and the code no_such_cell, with the names there are, for spec run, spec check and a background run, and nothing is recorded"
check = "test crates/ledgerbook-cli/tests/spec.rs::a_cell_no_spec_has_is_refused_before_anything_runs"

[[claim]]
id = "c35"
text = "a cell is named by its group, and a chosen cell keeps its grid position"
check = "test crates/ledgerbook-spec/tests/spec.rs::a_grid_cell_is_named_by_its_group_and_keeps_its_position"

[[claim]]
id = "c36"
text = "with no name every cell is chosen, in grid order"
check = "test crates/ledgerbook-spec/tests/spec.rs::no_name_chooses_every_cell"

[[claim]]
id = "c37"
text = "the runner runs only the chosen cells, and refuses an unknown name before it runs anything"
check = "test crates/ledgerbook-runner/tests/runner/core.rs::only_the_named_cell_runs_and_it_keeps_its_grid_position"

[[claim]]
id = "c38"
text = "a spec run without --cell records every recorded run of every cell, as before"
check = "test crates/ledgerbook-cli/tests/spec.rs::spec_run_records_every_recorded_run_and_no_warm_up_run"

[[claim]]
id = "c39"
text = "the schema document names the cell field of each checked cell and the no_such_cell code, and matches its snapshot"
check = "test crates/ledgerbook-cli/tests/store.rs::the_schema_document_matches_its_snapshot"

[[claim]]
id = "c40"
text = "a name that no group has is refused as NoSuchCell, with the groups there are, sorted"
check = "test crates/ledgerbook-spec/tests/spec.rs::a_name_no_cell_has_is_refused_with_the_names_there_are"
+++
# Declarative TOML Specs, Output Modes, Concurrent Copies, and Cell Selection

## Current State

`ledgerbook` runs single commands (`ledgerbook run`) and declarative TOML measurement grids (`ledgerbook spec check`, `ledgerbook spec run`) directly without a shell, recording every repetition with its wall time, completion status, spec SHA-256 identity, and conditions.

### Single Command Runs (`ledgerbook run`)

- Executes an argv directly via `ledgerbook-run` and parses one JSON run from stdout using the same parser and optional `recorded_at_ms` (whole milliseconds since 1970) validation as `ledgerbook record`.
- Fails with stable codes and stores nothing on missing command (`no_command`, exit 2), unstartable binary (`command_not_started`, exit 1), non-zero exit (`command_failed`, exit 1), or invalid JSON run (`command_output_invalid`, exit 1).

### TOML Spec Grids and Runner Semantics

- **Grid expansion (`ledgerbook-spec`):** Expands `[grid]` parameters in name/list order up to a hard cap of 1,000 cells before allocation (`spec_too_large`), substituting `{name}` placeholders (literal `{{`/`}}`), checking for static condition clashes (`spec_name_clash`), and stamping `spec_sha256` and `spec_version` onto every run.
- **Warmup, repeats, and failure recording (`ledgerbook-runner`):** Runs `warmup` unrecorded iterations followed by `repeat` recorded iterations under per-run `timeout`. Failed or timed-out runs are recorded with `completed = false` and `wall_time` so pass rates are measurable; unstartable binaries stop the spec with exit 1.
- **Targeted cell reruns (`--cell NAME`):** Repeatable on `spec check` and `spec run` (including background runs). Selects cells by their group name while preserving original grid positions and `spec_sha256`. Unknown cell names fail before execution with `no_such_cell` (exit 2) listing sorted known cell names.

### Output Modes and Concurrent Copies

- **`output = "one"` (default):** Reads one JSON run document, or extracts typed observations from arbitrary JSON via `[[observe]]` RFC 6901 JSON Pointers (`number` with unit/direction, `flag`, `text`) with optional `equals` assertions. Missing pointers, wrong types, or `equals` mismatches fail the run with explicit diagnostics rather than leaving silent gaps.
- **`output = "lines"`:** Streams JSON Lines (up to 10,000 lines, 1 MiB/line), recording each line immediately as a run (or after service stop for `lifetime = "cell"` services so `service_peak_memory` attaches). Malformed lines and non-zero exits append a failed run without discarding earlier runs. Refused alongside `copies`, `run`-lifetime services, `http`, or `[[prediction]]`.
- **`output = "none"`:** Discards stdout and passes on exit 0 within timeout, recording runner observations (`wall_time`, `peak_memory`, `completed`, optional `http`). Refused with `[[observe]]`.
- **Concurrent copies (`copies = 1..=64`):** Launches all copies simultaneously on separate threads and records one run per repetition (`wall_time`, `copy_time_median`, `copy_time_max`, `copies_passed`, `completed`, and `NAME_median`/`NAME_max`/`NAME_sum` for numeric observations present with identical units across all passing copies). Refused with `service`, `http`, or `prediction`.

## Rationale & Trade-offs

- **Direct argv execution over shell strings:** Avoids cross-platform quoting ambiguity; callers needing pipelines explicitly invoke `sh -c`.
- **JSON + RFC 6901 pointers over regex extraction or query languages:** One typed observation model avoids per-script wrapper code and regex dialects while catching renamed fields as explicit failures.
- **Recording failures during spec runs but not `ledgerbook run`:** Specs measure reliability as well as latency, whereas `ledgerbook run` wraps a single ad-hoc producer where failed commands should leave the store clean.
- **Single aggregated run per `copies` repetition:** Preserves statistical independence between repetitions for `compare` instead of miscounting concurrent copies as independent samples.
- **Keeping the 1,000-cell cap:** Preserves compatibility with real sweeps while preventing accidental combinatorial blow-up.

## Verification

- Spec parsing, grid ordering/limits, RFC 6901 pointer/equals validation, `copies` bounds, and `--cell` selection are verified in `crates/ledgerbook-spec/tests/spec.rs`.
- Runner warmup/repeat, failure recording, `observe`, `none`, `lines`, `copies`, and cell filtering are verified in `crates/ledgerbook-runner/tests/runner/`.
- CLI error codes, `recorded_at_ms` schema parity, and schema snapshots are verified in `crates/ledgerbook-cli/tests/` and `crates/ledgerbook-json/`.
- The 1,000-cell cap audit is documented in [measurements/grid/README.md](../../measurements/grid/README.md).
