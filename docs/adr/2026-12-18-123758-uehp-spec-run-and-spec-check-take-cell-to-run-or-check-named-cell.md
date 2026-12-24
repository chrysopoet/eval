# ADR chrysopoet/ledgerbook/uehp: spec run and spec check take --cell to run or check named cells

## Context

A measurement sometimes needs one cell rerun after a fix to the program it measures. Running the whole spec also runs the cells that did not change, which costs time and adds runs that were not asked for. [ADR dz8c](2026-12-03-153149-dz8c-spec-and-runner.md) runs every cell, and [ADR yufv](2026-12-06-150927-yufv-measurement-workflow-and-discovery.md) names the workflow the runs belong to.

## Decision

- **`spec run FILE --cell NAME`** runs only the named cells, each with its whole grid of warm-up and recorded runs. `--cell` is repeatable. The cells run in the spec's `order`, among the chosen cells only.
- **A cell is named by its group:** the `[[cell]]` name, or the grid values joined by `_`, or the group the spec's `group` template gives. The runner and the CLI use the same naming.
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
