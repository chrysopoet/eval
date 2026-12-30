+++
id = "chrysopoet/ledgerbook/uehp"
area = "interfaces"
needs = ["chrysopoet/ledgerbook/dz8c", "chrysopoet/ledgerbook/yufv"]

[[claim]]
id = "c1"
text = "spec run --cell NAME runs only the named cell, with its whole grid of warm-up and recorded runs, and records its runs with the cell's grid position"
check = "test crates/ledgerbook-cli/tests/spec.rs::spec_run_with_a_cell_records_only_that_cells_runs"

[[claim]]
id = "c2"
text = "spec check --cell NAME lists only the named cells, with their grid positions, and counts only their recorded runs"
check = "test crates/ledgerbook-cli/tests/spec.rs::spec_check_with_a_cell_lists_only_that_cell"

[[claim]]
id = "c3"
text = "a name no cell has is refused with exit 2 and the code no_such_cell, with the names there are, for spec run, spec check and a background run, and nothing is recorded"
check = "test crates/ledgerbook-cli/tests/spec.rs::a_cell_no_spec_has_is_refused_before_anything_runs"

[[claim]]
id = "c4"
text = "a cell is named by its group, and a chosen cell keeps its grid position"
check = "test crates/ledgerbook-spec/tests/spec.rs::a_grid_cell_is_named_by_its_group_and_keeps_its_position"

[[claim]]
id = "c5"
text = "with no name every cell is chosen, in grid order"
check = "test crates/ledgerbook-spec/tests/spec.rs::no_name_chooses_every_cell"

[[claim]]
id = "c9"
text = "a name that no group has is refused as NoSuchCell, with the groups there are, sorted"
check = "test crates/ledgerbook-spec/tests/spec.rs::a_name_no_cell_has_is_refused_with_the_names_there_are"

[[claim]]
id = "c6"
text = "the runner runs only the chosen cells, and refuses an unknown name before it runs anything"
check = "test crates/ledgerbook-runner/tests/runner/core.rs::only_the_named_cell_runs_and_it_keeps_its_grid_position"

[[claim]]
id = "c7"
text = "a spec run without --cell records every recorded run of every cell, as before"
check = "test crates/ledgerbook-cli/tests/spec.rs::spec_run_records_every_recorded_run_and_no_warm_up_run"

[[claim]]
id = "c8"
text = "the schema document names the cell field of each checked cell and the no_such_cell code, and matches its snapshot"
check = "test crates/ledgerbook-cli/tests/store.rs::the_schema_document_matches_its_snapshot"
+++
# spec run and spec check take --cell to run or check named cells

## Context

A measurement sometimes needs one cell rerun after a fix to the program it measures. Running the whole spec also runs the cells that did not change, which costs time and adds runs that were not asked for. [ADR dz8c](2026-12-03-153149-dz8c-spec-and-runner.md) runs every cell, and [ADR yufv](2026-12-06-150927-yufv-measurement-workflow-and-discovery.md) names the workflow the runs belong to.

## Current State

- **`spec run FILE --cell NAME`** runs only the named cells, each with its whole grid of warm-up and recorded runs. `--cell` is repeatable. The cells run in the spec's `order`, among the chosen cells only.
- **A cell is named by its group.** The runner and CLI use the same explicit group, joined grid values including any named cell, or measurement name for a cell with no parameters.
- **A chosen cell keeps its grid position.** Its runs record it as `cell`, as a run of the whole spec does, and progress counts it among all the cells.
- **`spec check FILE --cell NAME`** lists and counts only the named cells, and its recorded runs are those of the chosen cells.
- **A name no cell has is refused** with exit 2 and the code `no_such_cell`. The error lists the names there are, in `known`. It is refused before a batch is announced, and before a background job starts. Nothing is recorded.
- **Without `--cell`,** every cell runs, as before.

## Consequences

- One cell can be measured again, and its runs join the store under the group they had before.
- The spec file is not changed by a choice of cells, so the runs of a chosen cell record the same `spec_sha256` as the runs of the whole spec.
- The `schema` document gains the `cell` field of each cell `spec check` lists, and the `no_such_cell` error code. Its snapshot changes.

## Alternatives considered

- **A separate spec file for each cell.** Each cell's command would be copied, and a change to the spec would have to be made in every copy. Rejected.
- **A shell wrapper that filters the cells by name.** The filter sits outside the tool, so the tool cannot refuse an unknown name, and `spec check` cannot show what the filter chooses. Rejected.
- **A filter on the runs once they are recorded.** A run is recorded after it has run, so a filter there cannot choose what runs. Rejected.
