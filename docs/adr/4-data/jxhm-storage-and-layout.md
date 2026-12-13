+++
id = "jxhm"
title = "Storage and crate layout"
date = 2026-12-03
needs = ["bdbx"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "A store file with a newer schema version is refused and left unchanged"
check = "test crates/ledgerbook-sqlite/src/lib.rs::a_newer_schema_is_refused_not_changed"

[[claims]]
id = "c2"
text = "The SQLite store passes the same store contract as the in-memory store"
check = "test crates/ledgerbook-sqlite/src/lib.rs::the_sqlite_store_passes_the_store_contract"

[[claims]]
id = "c3"
text = "Each crate depends only on the crates it is allowed"
check = "test crates/ledgerbook-cli/tests/architecture.rs::every_ledgerbook_crate_depends_only_on_its_allowed_crates"
+++
# ADR jxhm: Storage and crate layout

## Context

[ADR bdbx](../1-product/bdbx-ledgerbook-product.md) says the store is the core, sits behind a port, and that layers are separate crates. It left the storage engine and the crate split open. Both are needed before the first code, since every later layer records through the store.

## Decision

**Storage: SQLite, behind the store port.** One file holds every run. The core defines the `RunStore` port (`insert`, `get`, `list`) and the rule for recording (`record`, which validates before it stores). The SQLite adapter is `ledgerbook-sqlite`. A run is never updated, and no single run is deleted.

- **Schema version.** The file records its schema version in `PRAGMA user_version`. A file with a newer version is refused, never changed.
- **Observations and conditions** are stored as JSON text in the same format as the input, so the stored form and the input form cannot drift.
- **The raw input** is kept as text, so a run can be read again exactly as it was given.
- **Filters** on measurement and group are done in SQL. Conditions are matched in Rust for now. Conditions are indexed when the data needs it, not before.

**Crate layout** (names follow organisation ADR 0001):

| Crate | Kind | Depends on |
|---|---|---|
| `ledgerbook` | core: domain types, store port, recording and summary rules | nothing |
| `ledgerbook-json` | the JSON form of runs | `ledgerbook` |
| `ledgerbook-sqlite` | SQLite adapter of the store port | `ledgerbook`, `ledgerbook-json` |
| `ledgerbook-testkit` | in-memory store, fixtures, the store contract | `ledgerbook` |
| `ledgerbook-cli` | the `ledgerbook` binary | `ledgerbook`, `ledgerbook-json`, `ledgerbook-sqlite` |

This is the layout this ADR decides. Later ADRs add crates, each listed in the ADR that adds it, and the binary depends on them as well. The dependency rule below covers every crate.

- **Contract tests.** The store contract lives in the test kit. Every store runs it on an empty store, so the in-memory and SQLite stores must behave the same.
- **Dependency rule.** A test in `ledgerbook-cli` reads each crate's manifest and fails when a crate depends on one it must not. A new crate needs a rule there first.
- **Spec and runner** (layer 3) are not in this ADR. They come as their own piece, with the spec format (TOML, as proposed in ADR bdbx). They are separate crates, so the runner can move later; the ADR that decides them lists them.

## Consequences

**Positive**
- One file, no server, and it works the same on macOS, Linux and Windows (SQLite is bundled, so no system library is needed).
- A new storage engine is one adapter that passes the same contract.
- A refused newer file protects data written by a later version.

**Negative**
- Filtering on conditions loads runs into memory. This is fine at the current size and is a known limit to revisit.
- The schema is part of the format. Changing it needs a version bump and a migration.

## Alternatives considered

- **JSON Lines files.** Simple and diffable, but comparing and filtering grow harder over time, and appends from two processes need locking. Rejected.
- **DuckDB or Parquet.** Strong for analysis, but a heavier dependency for a store this size. Rejected for now; the port allows adding it later.
- **A server database.** Needs a process to run and manage, which a single-user measurement log does not need. Rejected.
