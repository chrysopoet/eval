# ledgerbook-sqlite

The SQLite adapter of the store port ([ADR bdbx](../../docs/adr/2026-12-03-095415-bdbx-ledgerbook-product.md)), and where a project's store is ([ADR tgwx](../../docs/adr/2026-12-03-102438-tgwx-workspaces-and-private-data.md)). It depends on [`ledgerbook`](../ledgerbook/README.md), [`ledgerbook-json`](../ledgerbook-json/README.md) and workroom's core.

- **One file holds every run.** SQLite is bundled, so no system library is needed.
- **Nothing is overwritten.** A run is inserted once, and removed only by `delete`. Tags are a table of their own (`tags`), so a run itself never changes ([ADR yufv](../../docs/adr/2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)).
- **The schema version** is kept in `PRAGMA user_version`: 2, which added the table of tags. A file of version 1 is upgraded in place; a file with a newer version is refused, never changed.
- **Observations and conditions** are stored as JSON text in the form of [`ledgerbook-json`](../ledgerbook-json/README.md), and the raw input of a run is kept as text, so a run reads back exactly as it was given.
- **Filters** on measurement and group are done in SQL. Conditions are matched in Rust.
- **`scan`** reads the rows one at a time, so a caller that keeps less than the runs, such as the overview of `measurement list`, reads a large store in little memory ([ADR yufv](../../docs/adr/2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)). With a limit it reads through `list`.
- **The store of a project** is `ledgerbook.db` (`FILE_NAME`) in the folder `ledgerbook` (`PRODUCT`) of its workspace. `locate_store(room, dir)` finds the workspace of `dir` with workroom, holds it for ledgerbook, and returns the file with the hold. Keep the hold while the store is used.

## Use

```rust
let room = workroom_fs::workroom(&workroom_fs::here()?);
let found = ledgerbook_sqlite::locate_store(&room, &dir)?;   // keep found.hold while working
let mut store = SqliteStore::open(&found.file)?;             // creates the file and its schema when missing
let id = ledgerbook::store::record(&mut store, run_data)?;
```

## Test

The store runs the contract of [`ledgerbook-testkit`](../ledgerbook-testkit/README.md) on an empty file, so it behaves like the in-memory store. A test finds the store of a workspace in a scratch home, and checks that the workspace is held while the store is used.
