+++
id = "chrysopoet/ledgerbook/sqlite-schema-v3"
area = "data"
needs = ["chrysopoet/ledgerbook/hardening"]

[[claim]]
id = "c1"
text = "Schema v3 separates condition_sets, narrow runs (with promoted batch_id and failed), sparse run_raw, WITHOUT ROWID tags and reserved_batches, and rebuildable derived condition_entries and batches tables."
check = "test crates/ledgerbook-sqlite/src/lib.rs::derived_condition_entries_and_batches_match_full_rebuild_property"

[[claim]]
id = "c2"
text = "Upgrading a v1 or v2 store to v3 is transactional, preserves exact runs.id and sqlite_sequence values, verifies run/tag/batch parity before swapping tables, and rolls back cleanly on corrupt rows."
check = "test crates/ledgerbook-sqlite/src/lib.rs::v2_to_v3_migration_preserves_ids_sequence_raw_tags_batches_and_creates_0o600_backup"

[[claim]]
id = "c3"
text = "ledgerbook migrate previews and executes explicit upgrades with a 0o600 WAL-safe VACUUM INTO backup snapshot before mutating the store, while read-only commands fail with store_schema_unsupported and an actionable migration hint."
check = "test crates/ledgerbook-cli/tests/store.rs::migrate_previews_and_upgrades_v2_store_with_0o600_backup_and_recovery_hint"

[[claim]]
id = "c4"
text = "EXPLAIN QUERY PLAN confirms index-backed measurement/group/batch/condition_entries lookups, O(1) batches table reads, and zero run_raw reads during scans."
check = "test crates/ledgerbook-sqlite/src/lib.rs::explain_query_plan_confirms_v3_indexes_condition_entries_batches_and_no_raw_reads"
+++
# SQLite schema v3 layout and transactional v2-to-v3 migration

## Current State

Schema version 3 (`PRAGMA user_version = 3`) organizes `ledgerbook-sqlite` into source tables and rebuildable derived tables:

- **`condition_sets (id INTEGER PRIMARY KEY, json TEXT UNIQUE NOT NULL)`** deduplicates canonical JSON condition maps across runs in a sweep so repeated metadata is stored once and cached per scan by integer ID.
- **`condition_entries (key, value, condition_set_id) WITHOUT ROWID`** indexes every `(key, value)` pair to its `condition_set_id`, enabling SQL `INTERSECT` pushdown for arbitrary `--condition` filters.
- **`runs (id INTEGER PRIMARY KEY AUTOINCREMENT, measurement, grp, batch_id, recorded_at_ms, failed, condition_set_id, observations)`** keeps scan rows narrow by promoting `batch_id` and `failed` to columns and moving raw text out of line.
- **`run_raw (run_id INTEGER PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE, raw TEXT NOT NULL)`** stores raw input payloads sparsely so non-raw scans (`scan`, `list`, `summary`, `report`) never read raw overflow pages; `ReadStore::get` joins `run_raw` on demand.
- **`tags (run_id, tag) WITHOUT ROWID`** and **`reserved_batches (id) WITHOUT ROWID`** eliminate redundant rowid B-trees.
- **`batches (batch_id, measurement, first_ms, last_ms, last_run_id, run_count, failed_count) WITHOUT ROWID`** maintains per-batch counts, failure counts, and latest run IDs atomically on insert/delete so `batch_counts`, `contains_batch`, and `latest_batch` avoid full `runs` scans.

Both `condition_entries` and `batches` are pure derived tables that `SqliteStore::rebuild_derived_tables` can reconstruct deterministically from `runs` and `condition_sets`.

Existing v1/v2 stores are upgraded explicitly via `ledgerbook migrate [--dry-run] [--backup PATH]` (or programmatically via `SqliteStore::migrate` / `SqliteStore::open`). Before mutating the store, `migrate` creates a WAL-safe `0o600` backup snapshot using `VACUUM INTO` inside a private `0o700` staging directory and atomically links it into place, runs the single-transaction table rebuild + parity check + `sqlite_sequence` preservation, and compacts the file with `VACUUM` + `PRAGMA wal_checkpoint(TRUNCATE)`. Read-only `SqliteStore::inspect` refuses pre-v3 stores with `StoreError::UnsupportedSchema` (`store_schema_unsupported`) and a recovery hint pointing to `ledgerbook migrate --dry-run` and `ledgerbook migrate`.

## Rationale & Trade-offs

Post-v2 benchmarks (`crates/ledgerbook-sqlite/measurements/memory/schema_v3.toml`, recorded in `ledgerbook-schema-v3`) justified moving beyond v2 expression indexes:

- **Condition-filter pushdown (`cond-filter-100k`, 1% selectivity on 100k runs):** median wall time dropped from **84.097 ms** (`20261230T163548-1bd1`) to **19.920 ms** (`20261230T164515-15f6`, **4.22× faster**).
- **Batch summary and latest-batch lookups (`batch-counts-100k`, `batch-last-100k`):** median wall time dropped from **93.947 ms → 7.333 ms** (**12.81× faster**, peak RSS **5.562 → 3.203 MiB**) and **50.538 ms → 5.007 ms** (**10.09× faster**, peak RSS **7.672 → 3.172 MiB**).
- **Narrow non-raw scans (`raw-scan`, 20k runs with 4 KiB `raw`):** median wall time dropped from **65.056 ms → 34.048 ms** (**1.91× faster**) by omitting `run_raw` overflow pages from `scan`/`list`.
- **Storage footprint:** `scale100k.sqlite` shrank by **14.4%** (**38.426 → 32.898 MiB**) due to `condition_sets` deduplication even after adding all v3 indexes and derived tables. `raw20k.sqlite` grew by **5.4%** (**89.102 → 93.953 MiB**) when every row carries a 4 KiB raw payload because `run_raw` maintains a separate B-tree; this modest disk trade-off is worth halving non-raw scan latency.

**Rejected alternatives:**
- *Keeping JSON extraction indexes on v2:* could not index arbitrary `--condition key=value` keys without full candidate scans, and still scanned overflow pages when `raw` sat inline in `runs`.
- *Online backup via `rusqlite` `backup` feature:* avoided adding a new feature flag by using SQLite's built-in `VACUUM INTO`, which produces a compact, WAL-consistent single-file snapshot with zero extra dependencies.
- *Silent migration inside `inspect()`:* rejected because read-only commands must never mutate store files or surprise concurrent readers.

## Verification

- `c1`, `c2`: `cargo test --offline -p ledgerbook-sqlite` — `v2_to_v3_migration_preserves_ids_sequence_raw_tags_batches_and_creates_0o600_backup`, `v2_to_v3_migration_rolls_back_atomically_on_corrupt_row`, `derived_condition_entries_and_batches_match_full_rebuild_property`, `the_sqlite_store_passes_the_store_contract`.
- `c3`: `cargo test --offline -p ledgerbook-cli --test store migrate_previews_and_upgrades_v2_store_with_0o600_backup_and_recovery_hint` and `the_schema_document_matches_its_snapshot`.
- `c4`: `cargo test --offline -p ledgerbook-sqlite explain_query_plan_confirms_v3_indexes_condition_entries_batches_and_no_raw_reads` and `crates/ledgerbook-sqlite/measurements/memory/schema_v3.toml` batches `20261230T163548-1bd1` (v2) vs `20261230T164515-15f6` (v3).
