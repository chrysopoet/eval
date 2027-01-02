+++
id = "chrysopoet/eval/sqlite-schema-v3"
area = "data"
needs = ["chrysopoet/eval/hardening"]

[[claim]]
id = "c1"
text = "Schema v3 separates condition_sets, narrow runs (with promoted batch_id and failed), sparse run_raw, WITHOUT ROWID tags and reserved_batches, and rebuildable derived condition_entries and batches tables."
check = "test crates/poet-eval-sqlite/src/tests.rs::derived_condition_entries_and_batches_match_full_rebuild_property"

[[claim]]
id = "c2"
text = "New stores initialize directly at schema v3 with full run/raw/tag/batch/condition persistence, while any store with a different user_version (including pre-v3 files) is refused without modifying the file."
check = "test crates/poet-eval-sqlite/src/tests.rs::pre_v3_stores_are_refused_without_modification"

[[claim]]
id = "c3"
text = "CLI read and write commands refuse non-v3 stores with store_schema_unsupported and an actionable recovery hint while leaving the store file untouched."
check = "test crates/poet-eval-cli/tests/store.rs::pre_v3_store_is_refused_with_store_schema_unsupported"

[[claim]]
id = "c4"
text = "EXPLAIN QUERY PLAN confirms index-backed measurement/group/batch/condition_entries lookups, O(1) batches table reads, and zero run_raw reads during scans."
check = "test crates/poet-eval-sqlite/src/tests.rs::explain_query_plan_confirms_v3_indexes_condition_entries_batches_and_no_raw_reads"
+++
# SQLite schema v3 layout

## Current State

Schema version 3 (`PRAGMA user_version = 3`) organizes `poet-eval-sqlite` into source tables and rebuildable derived tables:

- **`condition_sets (id INTEGER PRIMARY KEY, json TEXT UNIQUE NOT NULL)`** deduplicates canonical JSON condition maps across runs in a sweep so repeated metadata is stored once and cached per scan by integer ID.
- **`condition_entries (key, value, condition_set_id) WITHOUT ROWID`** indexes every `(key, value)` pair to its `condition_set_id`, enabling SQL `INTERSECT` pushdown for arbitrary `--condition` filters.
- **`runs (id INTEGER PRIMARY KEY AUTOINCREMENT, measurement, grp, batch_id, recorded_at_ms, failed, condition_set_id, observations)`** keeps scan rows narrow by promoting `batch_id` and `failed` to columns and moving raw text out of line.
- **`run_raw (run_id INTEGER PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE, raw TEXT NOT NULL)`** stores raw input payloads sparsely so non-raw scans (`scan`, `list`, `summary`, `report`) never read raw overflow pages; `ReadStore::get` joins `run_raw` on demand.
- **`tags (run_id, tag) WITHOUT ROWID`** and **`reserved_batches (id) WITHOUT ROWID`** eliminate redundant rowid B-trees.
- **`batches (batch_id, measurement, first_ms, last_ms, last_run_id, run_count, failed_count) WITHOUT ROWID`** maintains per-batch counts, failure counts, and latest run IDs atomically on insert/delete so `batch_counts`, `contains_batch`, and `latest_batch` avoid full `runs` scans.

Both `condition_entries` and `batches` are pure derived tables that `SqliteStore::rebuild_derived_tables` can reconstruct deterministically from `runs` and `condition_sets`.

New store files (`PRAGMA user_version = 0`) initialize directly at schema v3 on `SqliteStore::open`. Both `SqliteStore::open` and `SqliteStore::inspect` refuse any existing store whose `user_version` differs from 3 with `StoreError::UnsupportedSchema` (`store_schema_unsupported`) before opening a write transaction or modifying the file.

## Rationale & Trade-offs

Post-v2 benchmarks (`crates/poet-eval-sqlite/measurements/memory/schema_v3.toml`, recorded in `poet-eval-schema-v3`) justified moving beyond v2 expression indexes:

- **Condition-filter pushdown (`cond-filter-100k`, 1% selectivity on 100k runs):** median wall time dropped from **84.097 ms** (`20261230T163548-1bd1`) to **19.920 ms** (`20261230T164515-15f6`, **4.22× faster**).
- **Batch summary and latest-batch lookups (`batch-counts-100k`, `batch-last-100k`):** median wall time dropped from **93.947 ms → 7.333 ms** (**12.81× faster**, peak RSS **5.562 → 3.203 MiB**) and **50.538 ms → 5.007 ms** (**10.09× faster**, peak RSS **7.672 → 3.172 MiB**).
- **Narrow non-raw scans (`raw-scan`, 20k runs with 4 KiB `raw`):** median wall time dropped from **65.056 ms → 34.048 ms** (**1.91× faster**) by omitting `run_raw` overflow pages from `scan`/`list`.
- **Storage footprint:** `scale100k.sqlite` shrank by **14.4%** (**38.426 → 32.898 MiB**) due to `condition_sets` deduplication even after adding all v3 indexes and derived tables. `raw20k.sqlite` grew by **5.4%** (**89.102 → 93.953 MiB**) when every row carries a 4 KiB raw payload because `run_raw` maintains a separate B-tree; this modest disk trade-off is worth halving non-raw scan latency.

**Rejected alternatives:**
- *Keeping JSON extraction indexes on v2:* could not index arbitrary `--condition key=value` keys without full candidate scans, and still scanned overflow pages when `raw` sat inline in `runs`.
- *Retaining permanent in-place v1/v2 migration code and a `migrate` subcommand:* removed in `v0.3.0` to avoid carrying ~1,000 lines of schema-upgrade and backup machinery for retired pre-v3 formats; pre-v3 files fail fast and cleanly without mutation.

## Verification

- `c1`, `c2`: `cargo test --offline -p poet-eval-sqlite` — `derived_condition_entries_and_batches_match_full_rebuild_property`, `pre_v3_stores_are_refused_without_modification`, `schema_v3_stores_raw_tags_batches_and_conditions_across_reopen`, `the_sqlite_store_passes_the_store_contract`.
- `c3`: `cargo test --offline -p poet-eval-cli --test store pre_v3_store_is_refused_with_store_schema_unsupported` and `the_schema_document_matches_its_snapshot`.
- `c4`: `cargo test --offline -p poet-eval-sqlite explain_query_plan_confirms_v3_indexes_condition_entries_batches_and_no_raw_reads` and `crates/poet-eval-sqlite/measurements/memory/schema_v3.toml` batches `20261230T163548-1bd1` (v2) vs `20261230T164515-15f6` (v3).
