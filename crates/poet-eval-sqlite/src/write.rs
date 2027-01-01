//! Write transactions, batch reservation, derived-table rebuilds, and [`RunStore`] implementation.

use std::collections::BTreeSet;

use poet_eval::domain::{check_name, RunData, RunId};
use poet_eval::error::StoreError;
use poet_eval::store::RunStore;
use poet_eval::workflow::BATCH;
use poet_eval_json as json;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use crate::{schema, unreachable, ReadWrite, SqliteStore};

impl SqliteStore<ReadWrite> {
    /// Recheck a preview and publish the selected changes with no intervening writer.
    /// The connection is consumed so a refusal or unwind rolls back on close.
    pub fn reviewed_write<T, E: From<StoreError>>(
        mut self,
        work: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Result<T, E> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(unreachable)?;
        let value = work(&mut self)?;
        self.conn.execute_batch("COMMIT").map_err(unreachable)?;
        Ok(value)
    }

    /// Reserve an execution identity before launching any work. The runner's shuffle seed
    /// stays unchanged on collision. Reservations survive empty runs and later deletion.
    pub fn reserve_batch(
        &mut self,
        now_ms: i64,
        candidate: &poet_eval::workflow::Batch,
    ) -> Result<String, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(unreachable)?;
        for offset in 0..=u16::MAX {
            let id = poet_eval::workflow::batch_candidate(now_ms, candidate.seed, offset);
            let changed = tx
                .execute(
                    "INSERT OR IGNORE INTO reserved_batches (id)
                     SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM batches WHERE batch_id = ?1)",
                    [&id],
                )
                .map_err(unreachable)?;
            if changed == 1 {
                tx.commit().map_err(unreachable)?;
                return Ok(id);
            }
        }
        Err(StoreError::Unreachable(
            "no batch identifiers left in this UTC second".into(),
        ))
    }

    /// Rebuild 100%-derived tables (`condition_entries` and `batches`) from authoritative tables.
    pub fn rebuild_derived_tables(&mut self) -> Result<(), StoreError> {
        self.write_tx(schema::rebuild_derived_tables_in_tx)
    }

    pub(crate) fn write_tx<T>(
        &mut self,
        work: impl FnOnce(&Connection) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        if self.conn.is_autocommit() {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(unreachable)?;
            let value = work(&tx)?;
            tx.commit().map_err(unreachable)?;
            Ok(value)
        } else {
            let tx = self.conn.savepoint().map_err(unreachable)?;
            let value = work(&tx)?;
            tx.commit().map_err(unreachable)?;
            Ok(value)
        }
    }
}

impl RunStore for SqliteStore<ReadWrite> {
    /// Stores the run as given. Callers record through `poet_eval::store::record`, which validates it.
    fn insert(&mut self, data: RunData) -> Result<RunId, StoreError> {
        self.write_tx(|tx| {
            let set_id = schema::intern_condition_set(tx, &data.conditions)?;
            let batch_id = data.conditions.get(BATCH).map(String::as_str);
            let failed = i64::from(data.is_failed());
            let mut insert_run = tx
                .prepare_cached(
                    "INSERT INTO runs
                         (measurement, grp, batch_id, recorded_at_ms, failed, condition_set_id, observations)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )
                .map_err(unreachable)?;
            insert_run
                .execute(params![
                    &data.measurement,
                    &data.group,
                    batch_id,
                    data.recorded_at_ms,
                    failed,
                    set_id,
                    json::observations_to_json(&data.observations).to_string(),
                ])
                .map_err(unreachable)?;
            let id = tx.last_insert_rowid();
            if let Some(raw) = &data.raw {
                let mut insert_raw = tx
                    .prepare_cached("INSERT INTO run_raw (run_id, raw) VALUES (?1, ?2)")
                    .map_err(unreachable)?;
                insert_raw.execute(params![id, raw]).map_err(unreachable)?;
            }
            if let Some(batch) = batch_id {
                schema::upsert_batch_row(
                    tx,
                    batch,
                    &data.measurement,
                    data.recorded_at_ms,
                    id,
                    failed,
                )?;
            }
            Ok(RunId(id))
        })
    }

    fn delete(&mut self, ids: &[RunId]) -> Result<usize, StoreError> {
        self.write_tx(|tx| {
            check_all(tx, ids)?;
            let mut affected_batches: BTreeSet<(String, String)> = BTreeSet::new();
            let mut affected_sets: BTreeSet<i64> = BTreeSet::new();
            {
                let mut meta = tx
                    .prepare_cached(
                        "SELECT batch_id, measurement, condition_set_id FROM runs WHERE id = ?1",
                    )
                    .map_err(unreachable)?;
                for id in ids {
                    let (batch_id, measurement, set_id): (Option<String>, String, i64) = meta
                        .query_row(params![id.0], |row| {
                            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                        })
                        .map_err(unreachable)?;
                    if let Some(batch) = batch_id {
                        affected_batches.insert((batch, measurement));
                    }
                    affected_sets.insert(set_id);
                }
            }
            let mut stmt = tx
                .prepare_cached("DELETE FROM runs WHERE id = ?1")
                .map_err(unreachable)?;
            let mut removed = 0;
            for id in ids {
                removed += stmt.execute(params![id.0]).map_err(unreachable)?;
            }
            for (batch_id, measurement) in affected_batches {
                schema::recompute_batch_row(tx, &batch_id, &measurement)?;
            }
            let mut prune_set = tx
                .prepare_cached(
                    "DELETE FROM condition_sets
                     WHERE id = ?1
                       AND NOT EXISTS (SELECT 1 FROM runs WHERE condition_set_id = ?1)",
                )
                .map_err(unreachable)?;
            for set_id in affected_sets {
                prune_set.execute(params![set_id]).map_err(unreachable)?;
            }
            Ok(removed)
        })
    }

    fn tag(&mut self, ids: &[RunId], tag: &str) -> Result<usize, StoreError> {
        check_name(tag).map_err(|_| StoreError::InvalidTag(tag.to_string()))?;
        self.write_tx(|tx| {
            check_all(tx, ids)?;
            let mut stmt = tx
                .prepare_cached("INSERT OR IGNORE INTO tags (run_id, tag) VALUES (?1, ?2)")
                .map_err(unreachable)?;
            let mut added = 0;
            for id in ids {
                added += stmt.execute(params![id.0, tag]).map_err(unreachable)?;
            }
            Ok(added)
        })
    }

    fn untag(&mut self, ids: &[RunId], tag: &str) -> Result<usize, StoreError> {
        self.write_tx(|tx| {
            let mut stmt = tx
                .prepare_cached("DELETE FROM tags WHERE run_id = ?1 AND tag = ?2")
                .map_err(unreachable)?;
            let mut taken = 0;
            for id in ids {
                taken += stmt.execute(params![id.0, tag]).map_err(unreachable)?;
            }
            Ok(taken)
        })
    }
}

/// Refuses with `NotFound` the first id that names no run.
pub(crate) fn check_all(conn: &Connection, ids: &[RunId]) -> Result<(), StoreError> {
    let mut stmt = conn
        .prepare_cached("SELECT id FROM runs WHERE id = ?1")
        .map_err(unreachable)?;
    for id in ids {
        let there: Option<i64> = stmt
            .query_row(params![id.0], |row| row.get(0))
            .optional()
            .map_err(unreachable)?;
        if there.is_none() {
            return Err(StoreError::NotFound(*id));
        }
    }
    Ok(())
}
