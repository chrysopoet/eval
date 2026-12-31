+++
id = "chrysopoet/ledgerbook/measurement-workflow"
area = "interfaces"
needs = ["chrysopoet/ledgerbook/store-and-workspaces", "chrysopoet/ledgerbook/spec-and-runner", "chrysopoet/ledgerbook/summary-and-compare"]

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
# Measurement Workflow, Batches, Reports, and Discovery

## Current State

Specs support untimed lifecycle steps (`setup`, `prepare`, `cleanup`), explicit cells and environment overrides, automatic machine/source/digest conditions, batch identities, execution ordering (`cells`, `interleaved`, `shuffled`), tagging and confirmed removal, background job tracking, baseline/drift reporting, and store discovery with known-name error reporting.

### Untimed lifecycle steps, cells, and automatic conditions

- **Untimed steps:** `setup` runs once before any cell (failure stops the spec with `setup_failed`, exit 1, recording nothing); `prepare` runs before every run including warm-ups; `cleanup` runs after every run regardless of pass/fail (`prepare`/`cleanup` failure marks the run failed and continues). None of the three is included in `wall_time` or other run observations.
- **Explicit cells and env:** `[[cell]]` entries define variants with their own `name` (exposed as `{cell}` and default group), `command`, `env`, `prepare`, and `conditions`, crossed with `[grid]` when present. Top-level and cell-level `env` accept placeholders, with cell entries taking precedence. Specs without a top-level `command` require one on every cell.
- **Automatic conditions:** Every run adds machine metadata (`cpu`, `cpus`, `memory_bytes`, `os_version` where available) and git metadata (`git_commit`, `git_dirty`) when inside a repository. `[conditions_from]` captures trimmed command output once at spec start; `[digests]` records `<name>_sha256` for configured files.

### Batches, execution order, tags, removal, and background jobs

- **Batches:** Every `spec run` receives a batch ID from `workflow::new_batch(now_ms, entropy)` formatted as UTC start plus four hex digits of its seed (e.g., `20261206T153012-4f2a`). `--batch ID` and `--batch last` filter `list`, `summary`, `compare`, `report`, and `measurement list`. When a workspace lookup misses a batch, registered Workroom workspaces are checked for batch IDs only so the error can name where the batch lives; standalone databases stay local.
- **Run order:** `order = "cells"` (default), `"interleaved"` (round-robin across cells after warm-up rounds), or `"shuffled"` (seeded per round via `seed` / `order_seed`). Cell-lifetime services require `order = "cells"`.
- **Tags and removal:** `ledgerbook tag --tag NAME` / `--remove` attach or remove tags in a separate table without mutating runs; `--without-tag NAME` excludes tagged runs. `ledgerbook rm RUN...` / `rm --batch ID` is the sole deletion path and requires interactive count confirmation or `--yes` (exit 2 otherwise).
- **Background jobs:** `ledgerbook spec run --background FILE` detaches a run into a workspace log and prints a job ID. `ledgerbook status [JOB]` lists jobs newest first (at most 10 unless `--all`) and counts completed/failed runs directly from the store by the job's recorded batch ID rather than parsing logs.

### Reports and drift detection

- **`ledgerbook report --measurement M --observation O [--baseline GROUP] [--markdown|--json]`** renders one row per group using the core `summary`/`compare` statistics, with percent delta and noise verdict against the optional baseline.
- **Text reports** compare exact value-count distributions against the baseline (including values beyond the 10-item display cap), retain groups missing the observation, report eligible/missing counts, exclude failed runs unless `--include-failed`, reject mixed kinds, and keep complete counts in JSON.
- **Drift detection (`workflow::drift`):** Splits each group's time-ordered numeric runs into earlier and later halves and compares them with the `compare` noise rule. Drift is judged only with at least 8 numbers (false-positive rate `2/70 = 2.9%`, the first size below 5%; fewer yield `drifted: null`), reporting `drift_percent` alongside the flag.

### Discovery, plain output, and schema layout

- **`ledgerbook measurement list`** streams runs through the store port's `scan` method (`overview::describe`), reporting per-measurement run counts, time range, groups, batches (with ID, count, and timestamp; omitted with `--compact`), and observations by kind/unit/direction.
- **Known-name errors:** Misspelled measurements (`unknown_measurement`), observations (`unknown_observation`), or groups (`no_such_group`) fail with exit 2 and return sorted valid names in text and in JSON's `known` field. Valid names with filters that match zero runs return an empty answer with exit 0.
- **Output and schema conventions:** Usage errors preserve clap's diagnostic lines; timestamps print as ISO-8601 UTC (`recorded_at_ms` in JSON); help text avoids ADR references; `ledgerbook schema` organizes inputs under `input.run` and `input.spec`, keeps top-level `observations`, and is snapshot-tested.

## Rationale & Trade-offs

- **Eliminating shell wrappers:** Moving `setup`/`prepare`/`cleanup`, interleaved/shuffled ordering, automatic provenance conditions, batch tracking, background jobs, and Markdown reporting into `ledgerbook` removes ad-hoc wrapper scripts that previously skewed timings, mixed sittings, and introduced transcription errors.
- **Store-backed job counts and streaming discovery:** Counting background job progress from the SQLite store by batch ID prevents log-wording changes from breaking `status`; streaming `overview::describe` over `scan` bounds overview memory while keeping aggregation rules in the core library rather than SQL adapters.
- **Eight-run drift minimum:** Flagging drift on 4–7 runs produces 10–33% false positives on stationary runs; requiring at least 8 runs keeps chance flags under 5% while letting `order = "interleaved"` guard smaller specs.
- **Explicit removal and separate tags:** Keeping tags in a side table preserves run immutability, while confirmed `rm` allows correcting botched batches without encouraging silent overwrites.

## Verification

Claims `c1`–`c17` cover untimed lifecycle steps, batch selection and ID format, execution orders, cell overrides, baseline reports, drift thresholds and false-positive rate, `measurement list`, known-name errors, empty filtered queries, background job `status`, and the `schema` snapshot. Verify via `cr8work adr verify chrysopoet/ledgerbook/measurement-workflow` and the workspace test suite.
