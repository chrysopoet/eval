//! SQLite schema v3 DDL and derived-table maintenance (`condition_sets`, `condition_entries`, `batches`).

use poet_eval::domain::Conditions;
use poet_eval::error::StoreError;
use poet_eval_json as json;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value as Json;

use crate::{classify_sqlite_error, corrupt, is_transient_or_io, unreachable};

/// The schema version this build reads and writes.
///
/// Version 3 separates interned `condition_sets`, narrow `runs` with promoted `batch_id` and
/// `failed`, sparse `run_raw`, `WITHOUT ROWID` `tags` and `reserved_batches`, and atomically
/// maintained, 100%-rebuildable derived `condition_entries` and `batches` tables.
pub const SCHEMA_VERSION: i64 = 3;

pub(crate) const SCHEMA_V3: &str = "
    CREATE TABLE IF NOT EXISTS reserved_batches (
        id TEXT PRIMARY KEY NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS condition_sets (
        id   INTEGER PRIMARY KEY,
        json TEXT UNIQUE NOT NULL
    );
    CREATE TABLE IF NOT EXISTS condition_entries (
        key              TEXT NOT NULL,
        value            TEXT NOT NULL,
        condition_set_id INTEGER NOT NULL REFERENCES condition_sets (id) ON DELETE CASCADE,
        PRIMARY KEY (key, value, condition_set_id)
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS runs (
        id               INTEGER PRIMARY KEY AUTOINCREMENT,
        measurement      TEXT NOT NULL,
        grp              TEXT,
        batch_id         TEXT,
        recorded_at_ms   INTEGER NOT NULL,
        failed           INTEGER NOT NULL,
        condition_set_id INTEGER NOT NULL REFERENCES condition_sets (id),
        observations     TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS run_raw (
        run_id INTEGER PRIMARY KEY REFERENCES runs (id) ON DELETE CASCADE,
        raw    TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS tags (
        run_id INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
        tag    TEXT NOT NULL,
        PRIMARY KEY (run_id, tag)
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS batches (
        batch_id     TEXT NOT NULL,
        measurement  TEXT NOT NULL,
        first_ms     INTEGER NOT NULL,
        last_ms      INTEGER NOT NULL,
        last_run_id  INTEGER NOT NULL,
        run_count    INTEGER NOT NULL,
        failed_count INTEGER NOT NULL,
        PRIMARY KEY (batch_id, measurement)
    ) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS runs_by_measurement ON runs (measurement, grp, id);
    CREATE INDEX IF NOT EXISTS runs_by_measurement_id ON runs (measurement, id);
    CREATE INDEX IF NOT EXISTS runs_by_batch ON runs (batch_id, id) WHERE batch_id IS NOT NULL;
    CREATE INDEX IF NOT EXISTS runs_by_condition_set ON runs (condition_set_id, id);
    CREATE INDEX IF NOT EXISTS batches_by_measurement_last ON batches (measurement, last_ms DESC, last_run_id DESC);
";

pub(crate) const V3_INDEXES: &str = "
    CREATE INDEX IF NOT EXISTS runs_by_measurement ON runs (measurement, grp, id);
    CREATE INDEX IF NOT EXISTS runs_by_measurement_id ON runs (measurement, id);
    CREATE INDEX IF NOT EXISTS runs_by_batch ON runs (batch_id, id) WHERE batch_id IS NOT NULL;
    CREATE INDEX IF NOT EXISTS runs_by_condition_set ON runs (condition_set_id, id);
    CREATE INDEX IF NOT EXISTS batches_by_measurement_last ON batches (measurement, last_ms DESC, last_run_id DESC);
";

/// Verify that all required v3 tables, columns, and indexes exist.
pub(crate) fn has_required_schema(conn: &Connection) -> Result<bool, StoreError> {
    for sql in [
        "SELECT id, measurement, grp, batch_id, recorded_at_ms, failed, condition_set_id, observations FROM runs LIMIT 0",
        "SELECT id, json FROM condition_sets LIMIT 0",
        "SELECT key, value, condition_set_id FROM condition_entries LIMIT 0",
        "SELECT run_id, raw FROM run_raw LIMIT 0",
        "SELECT run_id, tag FROM tags LIMIT 0",
        "SELECT id FROM reserved_batches LIMIT 0",
        "SELECT batch_id, measurement, first_ms, last_ms, last_run_id, run_count, failed_count FROM batches LIMIT 0",
    ] {
        match conn.prepare(sql) {
            Ok(_) => {}
            Err(error) if is_transient_or_io(&error) => return Err(unreachable(error)),
            Err(_) => return Ok(false),
        }
    }
    let indexes: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master
             WHERE type = 'index'
               AND name IN (
                   'runs_by_measurement',
                   'runs_by_measurement_id',
                   'runs_by_batch',
                   'runs_by_condition_set',
                   'batches_by_measurement_last'
               )",
            [],
            |row| row.get(0),
        )
        .map_err(classify_sqlite_error)?;
    Ok(indexes == 5)
}

pub(crate) fn table_exists(conn: &Connection, name: &str) -> Result<bool, StoreError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |row| row.get(0),
    )
    .map_err(classify_sqlite_error)
}

/// Intern canonical `conditions` into `condition_sets` and populate `condition_entries` on insert.
pub(crate) fn intern_condition_set(
    conn: &Connection,
    conditions: &Conditions,
) -> Result<i64, StoreError> {
    let canonical = json::conditions_to_json(conditions).to_string();
    let mut select = conn
        .prepare_cached("SELECT id FROM condition_sets WHERE json = ?1")
        .map_err(unreachable)?;
    if let Some(id) = select
        .query_row(params![&canonical], |row| row.get::<_, i64>(0))
        .optional()
        .map_err(unreachable)?
    {
        return Ok(id);
    }
    let mut insert_set = conn
        .prepare_cached("INSERT INTO condition_sets (json) VALUES (?1)")
        .map_err(unreachable)?;
    insert_set
        .execute(params![&canonical])
        .map_err(unreachable)?;
    let set_id = conn.last_insert_rowid();
    let mut insert_entry = conn
        .prepare_cached(
            "INSERT INTO condition_entries (key, value, condition_set_id) VALUES (?1, ?2, ?3)",
        )
        .map_err(unreachable)?;
    for (key, value) in conditions {
        insert_entry
            .execute(params![key, value, set_id])
            .map_err(unreachable)?;
    }
    Ok(set_id)
}

/// Atomically maintain the derived `batches` table when inserting a single run.
pub(crate) fn upsert_batch_row(
    conn: &Connection,
    batch_id: &str,
    measurement: &str,
    recorded_at_ms: i64,
    run_id: i64,
    failed: i64,
) -> Result<(), StoreError> {
    let mut stmt = conn
        .prepare_cached(
            "INSERT INTO batches (batch_id, measurement, first_ms, last_ms, last_run_id, run_count, failed_count)
             VALUES (?1, ?2, ?3, ?3, ?4, 1, ?5)
             ON CONFLICT(batch_id, measurement) DO UPDATE SET
                 first_ms = MIN(batches.first_ms, excluded.first_ms),
                 last_ms = CASE
                     WHEN excluded.last_ms > batches.last_ms
                       OR (excluded.last_ms = batches.last_ms AND excluded.last_run_id > batches.last_run_id)
                     THEN excluded.last_ms
                     ELSE batches.last_ms
                 END,
                 last_run_id = CASE
                     WHEN excluded.last_ms > batches.last_ms
                       OR (excluded.last_ms = batches.last_ms AND excluded.last_run_id > batches.last_run_id)
                     THEN excluded.last_run_id
                     ELSE batches.last_run_id
                 END,
                 run_count = batches.run_count + 1,
                 failed_count = batches.failed_count + excluded.failed_count",
        )
        .map_err(unreachable)?;
    stmt.execute(params![
        batch_id,
        measurement,
        recorded_at_ms,
        run_id,
        failed
    ])
    .map_err(unreachable)?;
    Ok(())
}

/// Recompute one `(batch_id, measurement)` entry in `batches` from authoritative `runs` after deletes.
pub(crate) fn recompute_batch_row(
    conn: &Connection,
    batch_id: &str,
    measurement: &str,
) -> Result<(), StoreError> {
    let mut agg = conn
        .prepare_cached(
            "SELECT min(recorded_at_ms), count(*), coalesce(sum(failed), 0)
             FROM runs
             WHERE batch_id = ?1 AND measurement = ?2",
        )
        .map_err(unreachable)?;
    let (first_ms, run_count, failed_count): (Option<i64>, i64, i64) = agg
        .query_row(params![batch_id, measurement], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(unreachable)?;
    if run_count == 0 {
        let mut del = conn
            .prepare_cached("DELETE FROM batches WHERE batch_id = ?1 AND measurement = ?2")
            .map_err(unreachable)?;
        del.execute(params![batch_id, measurement])
            .map_err(unreachable)?;
        return Ok(());
    }
    let first_ms = first_ms.expect("non-empty batch has min timestamp");
    let mut newest = conn
        .prepare_cached(
            "SELECT recorded_at_ms, id
             FROM runs
             WHERE batch_id = ?1 AND measurement = ?2
             ORDER BY recorded_at_ms DESC, id DESC
             LIMIT 1",
        )
        .map_err(unreachable)?;
    let (last_ms, last_run_id): (i64, i64) = newest
        .query_row(params![batch_id, measurement], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .map_err(unreachable)?;
    let mut replace = conn
        .prepare_cached(
            "INSERT OR REPLACE INTO batches
                 (batch_id, measurement, first_ms, last_ms, last_run_id, run_count, failed_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .map_err(unreachable)?;
    replace
        .execute(params![
            batch_id,
            measurement,
            first_ms,
            last_ms,
            last_run_id,
            run_count,
            failed_count
        ])
        .map_err(unreachable)?;
    Ok(())
}

/// Rebuild 100%-derived tables (`condition_entries` and `batches`) from authoritative `runs` and `condition_sets`.
pub(crate) fn rebuild_derived_tables_in_tx(conn: &Connection) -> Result<(), StoreError> {
    conn.execute_batch("DELETE FROM condition_entries; DELETE FROM batches;")
        .map_err(unreachable)?;
    {
        let mut sets = conn
            .prepare("SELECT id, json FROM condition_sets ORDER BY id")
            .map_err(classify_sqlite_error)?;
        let mut insert_entry = conn
            .prepare(
                "INSERT INTO condition_entries (key, value, condition_set_id) VALUES (?1, ?2, ?3)",
            )
            .map_err(unreachable)?;
        let mut rows = sets.query([]).map_err(classify_sqlite_error)?;
        while let Some(row) = rows.next().map_err(classify_sqlite_error)? {
            let set_id: i64 = row.get(0).map_err(unreachable)?;
            let text: String = row.get(1).map_err(unreachable)?;
            let parsed: Json = serde_json::from_str(&text).map_err(corrupt)?;
            let conditions = json::conditions_from_json(&parsed).map_err(corrupt)?;
            for (key, value) in conditions {
                insert_entry
                    .execute(params![key, value, set_id])
                    .map_err(unreachable)?;
            }
        }
    }
    {
        let mut runs = conn
            .prepare(
                "SELECT id, measurement, batch_id, recorded_at_ms, failed
                 FROM runs
                 WHERE batch_id IS NOT NULL
                 ORDER BY id",
            )
            .map_err(classify_sqlite_error)?;
        let mut rows = runs.query([]).map_err(classify_sqlite_error)?;
        while let Some(row) = rows.next().map_err(classify_sqlite_error)? {
            let run_id: i64 = row.get(0).map_err(unreachable)?;
            let measurement: String = row.get(1).map_err(unreachable)?;
            let batch_id: String = row.get(2).map_err(unreachable)?;
            let recorded_at_ms: i64 = row.get(3).map_err(unreachable)?;
            let failed: i64 = row.get(4).map_err(unreachable)?;
            upsert_batch_row(
                conn,
                &batch_id,
                &measurement,
                recorded_at_ms,
                run_id,
                failed,
            )?;
        }
    }
    Ok(())
}
