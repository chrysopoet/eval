# poet-eval-sqlite

The SQLite adapter of the store port ([store-and-workspaces](../../docs/adr/store-and-workspaces.md)). It depends on [`poet-eval`](../poet-eval/README.md), [`poet-eval-json`](../poet-eval-json/README.md) and poet-workspace's core.

- **One file holds every run.** SQLite is bundled, so no system library is needed.
- **Nothing is overwritten.** A run is inserted once, and removed only by `delete`. Tags are a table of their own (`tags`), so a run itself never changes ([measurement-workflow](../../docs/adr/measurement-workflow.md)).
- **The schema version** is kept in `PRAGMA user_version`: 3 ([sqlite-schema-v3](../../docs/adr/sqlite-schema-v3.md)). A file with any other non-zero version is refused, never changed.
- **Observations and conditions** are stored as JSON text in the form of [`poet-eval-json`](../poet-eval-json/README.md), and the raw input of a run is kept as text, so a run reads back exactly as it was given.
- **Filters** on measurement and group are done in SQL. Conditions are matched in Rust.
- **`scan`** reads the rows one at a time, so a caller that keeps less than the runs, such as the overview of `measurement list`, reads a large store in little memory ([measurement-workflow](../../docs/adr/measurement-workflow.md)). With a limit it reads through `list`.
- **The store of a project** is `poet-eval.db` (`FILE_NAME`) in the folder `poet-eval` (`PRODUCT`) of its workspace. `locate_store(workspaces, dir)` finds the workspace of `dir` with poet-workspace, holds it for poet-eval, and returns the file with the hold. Keep the hold while the store is used.

## Use

```rust
let workspaces = poet_workspace_fs::workspaces(&poet_workspace_fs::here()?);
let found = poet_eval_sqlite::locate_store(&workspaces, &dir)?;   // keep found.hold while working
let mut store = SqliteStore::open(&found.file)?;                  // creates the file and its schema when missing
let id = poet_eval::store::record(&mut store, run_data)?;
```

## Test

The store runs the contract of [`poet-eval-testkit`](../poet-eval-testkit/README.md) on an empty file, so it behaves like the in-memory store. A test finds the store of a workspace in a scratch home, and checks that the workspace is held while the store is used.
