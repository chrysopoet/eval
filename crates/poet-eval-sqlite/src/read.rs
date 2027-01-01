//! Read-only SQLite queries, snapshot scans, and [`ReadStore`] implementation.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use poet_eval::domain::{Conditions, Run, RunData, RunId};
use poet_eval::error::StoreError;
use poet_eval::store::{Filter, ReadStore, ScanLimits, ScanStats};
use poet_eval::workflow::BATCH;
use poet_eval_json as json;
use rusqlite::{params, params_from_iter, OptionalExtension};
use serde_json::Value as Json;

use crate::write::check_all;
use crate::{classify_sqlite_error, corrupt, unreachable, SqliteStore};

/// One entry from the derived `batches` metadata table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchSummary {
    /// Batch identifier (`conditions["batch"]`).
    pub batch_id: String,
    /// Measurement name.
    pub measurement: String,
    /// Earliest `recorded_at_ms` of a run in this `(batch_id, measurement)`.
    pub first_ms: i64,
    /// Latest `recorded_at_ms` of a run in this `(batch_id, measurement)`.
    pub last_ms: i64,
    /// Total runs in this `(batch_id, measurement)`.
    pub run_count: usize,
    /// Failed runs (`completed == false`) in this `(batch_id, measurement)`.
    pub failed_count: usize,
}

impl<M> SqliteStore<M> {
    /// Execute a multi-query read workflow inside one consistent `BEGIN DEFERRED` read snapshot.
    /// On [`crate::InspectStore`] the connection already holds a single read transaction, so `work`
    /// runs directly inside that pinned snapshot.
    pub fn read_snapshot<T, E>(&self, work: impl FnOnce(&Self) -> Result<T, E>) -> Result<T, E>
    where
        E: From<StoreError>,
    {
        if !self.conn.is_autocommit() {
            return work(self);
        }
        self.conn
            .execute_batch("BEGIN DEFERRED")
            .map_err(unreachable)?;
        let result = work(self);
        let _ = self.conn.execute_batch("ROLLBACK");
        result
    }

    /// Count completed and failed runs of a batch in O(1) via the derived `batches` table.
    pub fn batch_counts(&self, id: &str) -> Result<(usize, usize), StoreError> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT coalesce(sum(run_count), 0), coalesce(sum(failed_count), 0)
                 FROM batches
                 WHERE batch_id = ?1",
            )
            .map_err(classify_sqlite_error)?;
        let (total, failed): (usize, usize) = stmt
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(classify_sqlite_error)?;
        Ok((total.saturating_sub(failed), failed))
    }

    /// Look up an exact batch identifier in O(1) via the derived `batches` table.
    pub fn contains_batch(&self, id: &str) -> Result<bool, StoreError> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM batches WHERE batch_id = ?1)")
            .map_err(classify_sqlite_error)?;
        stmt.query_row([id], |row| row.get(0))
            .map_err(classify_sqlite_error)
    }

    /// Read batch summaries directly from the derived `batches` table in O(batches).
    pub fn batch_summaries(
        &self,
        measurement: Option<&str>,
    ) -> Result<Vec<BatchSummary>, StoreError> {
        let mut out = Vec::new();
        if let Some(m) = measurement {
            let mut stmt = self
                .conn
                .prepare_cached(
                    "SELECT batch_id, measurement, first_ms, last_ms, run_count, failed_count
                     FROM batches
                     WHERE measurement = ?1
                     ORDER BY batch_id ASC",
                )
                .map_err(classify_sqlite_error)?;
            let mut rows = stmt.query([m]).map_err(classify_sqlite_error)?;
            while let Some(row) = rows.next().map_err(classify_sqlite_error)? {
                out.push(BatchSummary {
                    batch_id: row.get(0).map_err(unreachable)?,
                    measurement: row.get(1).map_err(unreachable)?,
                    first_ms: row.get(2).map_err(unreachable)?,
                    last_ms: row.get(3).map_err(unreachable)?,
                    run_count: row.get(4).map_err(unreachable)?,
                    failed_count: row.get(5).map_err(unreachable)?,
                });
            }
        } else {
            let mut stmt = self
                .conn
                .prepare_cached(
                    "SELECT batch_id, measurement, first_ms, last_ms, run_count, failed_count
                     FROM batches
                     ORDER BY measurement ASC, batch_id ASC",
                )
                .map_err(classify_sqlite_error)?;
            let mut rows = stmt.query([]).map_err(classify_sqlite_error)?;
            while let Some(row) = rows.next().map_err(classify_sqlite_error)? {
                out.push(BatchSummary {
                    batch_id: row.get(0).map_err(unreachable)?,
                    measurement: row.get(1).map_err(unreachable)?,
                    first_ms: row.get(2).map_err(unreachable)?,
                    last_ms: row.get(3).map_err(unreachable)?,
                    run_count: row.get(4).map_err(unreachable)?,
                    failed_count: row.get(5).map_err(unreachable)?,
                });
            }
        }
        Ok(out)
    }

    /// Fetch one run by id, including its sparse `raw` payload if stored. Equivalent to [`ReadStore::get`].
    pub fn get(&self, id: RunId) -> Result<Run, StoreError> {
        <Self as ReadStore>::get(self, id)
    }

    /// List runs matching `filter`, oldest first. Equivalent to [`ReadStore::list`].
    pub fn list(&self, filter: &Filter) -> Result<Vec<Run>, StoreError> {
        <Self as ReadStore>::list(self, filter)
    }

    /// Stream matching runs through `visit`. Equivalent to [`ReadStore::scan`].
    pub fn scan(&self, filter: &Filter, visit: &mut dyn FnMut(&Run)) -> Result<(), StoreError> {
        <Self as ReadStore>::scan(self, filter, visit)
    }

    /// Stream matching runs while enforcing `limits` and returning [`ScanStats`].
    /// Equivalent to [`ReadStore::scan_with_stats`].
    pub fn scan_with_stats(
        &self,
        filter: &Filter,
        limits: ScanLimits,
        visit: &mut dyn FnMut(&Run) -> Result<(), StoreError>,
    ) -> Result<ScanStats, StoreError> {
        <Self as ReadStore>::scan_with_stats(self, filter, limits, visit)
    }

    /// List matching runs while enforcing `limits` and returning [`ScanStats`].
    /// Equivalent to [`ReadStore::list_with_stats`].
    pub fn list_with_stats(
        &self,
        filter: &Filter,
        limits: ScanLimits,
    ) -> Result<(Vec<Run>, ScanStats), StoreError> {
        <Self as ReadStore>::list_with_stats(self, filter, limits)
    }

    /// Return the tags on one run. Equivalent to [`ReadStore::tags_of`].
    pub fn tags_of(&self, id: RunId) -> Result<BTreeSet<String>, StoreError> {
        <Self as ReadStore>::tags_of(self, id)
    }

    /// Return the tags on many runs in one batched query. Equivalent to [`ReadStore::tags_of_many`].
    pub fn tags_of_many(
        &self,
        ids: &[RunId],
    ) -> Result<BTreeMap<RunId, BTreeSet<String>>, StoreError> {
        <Self as ReadStore>::tags_of_many(self, ids)
    }

    /// Return the newest matching batch id without loading observations or raw output.
    /// Equivalent to [`ReadStore::latest_batch`].
    pub fn latest_batch(&self, filter: &Filter) -> Result<Option<String>, StoreError> {
        <Self as ReadStore>::latest_batch(self, filter)
    }

    /// Streams candidate rows matching `filter` using a narrow projection that omits `run_raw`,
    /// caches decoded `Conditions` per `condition_set_id`, tracks [`ScanStats`], and enforces
    /// `limits`.
    fn each_bounded(
        &self,
        filter: &Filter,
        limits: ScanLimits,
        newest_first: bool,
        take: &mut dyn FnMut(Run) -> Result<(), StoreError>,
    ) -> Result<ScanStats, StoreError> {
        let order = if newest_first { "DESC" } else { "ASC" };
        let (where_sql, values) = build_where(filter, false);
        let sql = format!(
            "SELECT r.id, r.measurement, r.grp, r.recorded_at_ms, r.condition_set_id, cs.json, r.observations
             FROM runs r
             JOIN condition_sets cs ON cs.id = r.condition_set_id{where_sql}
             ORDER BY r.id {order}"
        );
        let mut statement = self.conn.prepare(&sql).map_err(classify_sqlite_error)?;
        let mut rows = statement
            .query(params_from_iter(values.iter()))
            .map_err(classify_sqlite_error)?;
        let mut stats = ScanStats::default();
        let mut cond_cache: BTreeMap<i64, Conditions> = BTreeMap::new();
        while let Some(row) = rows.next().map_err(classify_sqlite_error)? {
            stats.scanned += 1;
            limits.check_scanned(stats.scanned)?;
            let set_id: i64 = row.get(4).map_err(unreachable)?;
            let conditions = if let Some(cached) = cond_cache.get(&set_id) {
                cached.clone()
            } else {
                let cond_str = row
                    .get_ref(5)
                    .map_err(unreachable)?
                    .as_str()
                    .map_err(corrupt)?;
                let parsed = json::conditions_from_json(&parse(cond_str)?).map_err(corrupt)?;
                cond_cache.insert(set_id, parsed.clone());
                parsed
            };
            if !filter.matches_conditions(&conditions) {
                continue;
            }
            if let Some(limit) = filter.limit {
                if stats.matched >= limit {
                    stats.truncated = true;
                    break;
                }
            }
            stats.matched += 1;
            limits.check_matched(stats.matched)?;
            let obs_str = row
                .get_ref(6)
                .map_err(unreachable)?
                .as_str()
                .map_err(corrupt)?;
            let observations = json::observations_from_json(&parse(obs_str)?).map_err(corrupt)?;
            let run = Run {
                id: RunId(row.get(0).map_err(unreachable)?),
                data: RunData {
                    measurement: row.get(1).map_err(unreachable)?,
                    group: row.get(2).map_err(unreachable)?,
                    recorded_at_ms: row.get(3).map_err(unreachable)?,
                    conditions,
                    observations,
                    raw: None,
                },
            };
            take(run)?;
        }
        Ok(stats)
    }
}

pub(crate) fn build_where(filter: &Filter, require_batch_present: bool) -> (String, Vec<String>) {
    let mut clauses = Vec::new();
    let mut values = Vec::new();
    if let Some(measurement) = &filter.measurement {
        values.push(measurement.clone());
        clauses.push(format!("r.measurement = ?{}", values.len()));
    }
    if let Some(group) = &filter.group {
        values.push(group.clone());
        clauses.push(format!("r.grp = ?{}", values.len()));
    }
    if let Some(batch) = filter.conditions.get(BATCH) {
        values.push(batch.clone());
        clauses.push(format!("r.batch_id = ?{}", values.len()));
    } else if require_batch_present {
        clauses.push("r.batch_id IS NOT NULL".to_string());
    }
    let non_batch: Vec<(&String, &String)> = filter
        .conditions
        .iter()
        .filter(|(k, _)| k.as_str() != BATCH)
        .collect();
    if !non_batch.is_empty() {
        let mut parts = Vec::with_capacity(non_batch.len());
        for (key, value) in non_batch {
            values.push(key.clone());
            let k_idx = values.len();
            values.push(value.clone());
            let v_idx = values.len();
            parts.push(format!(
                "SELECT condition_set_id FROM condition_entries WHERE key = ?{k_idx} AND value = ?{v_idx}"
            ));
        }
        clauses.push(format!(
            "r.condition_set_id IN ({})",
            parts.join(" INTERSECT ")
        ));
    }
    if !filter.without_tags.is_empty() {
        let unique: BTreeSet<&str> = filter.without_tags.iter().map(String::as_str).collect();
        for tag in unique {
            values.push(tag.to_string());
            clauses.push(format!(
                "NOT EXISTS (SELECT 1 FROM tags WHERE tags.run_id = r.id AND tags.tag = ?{})",
                values.len()
            ));
        }
    }
    if clauses.is_empty() {
        (String::new(), values)
    } else {
        (format!(" WHERE {}", clauses.join(" AND ")), values)
    }
}

fn parse(text: &str) -> Result<Json, StoreError> {
    serde_json::from_str(text).map_err(corrupt)
}

impl<M> ReadStore for SqliteStore<M> {
    fn get(&self, id: RunId) -> Result<Run, StoreError> {
        let mut statement = self
            .conn
            .prepare_cached(
                "SELECT r.id, r.measurement, r.grp, r.recorded_at_ms, cs.json, r.observations, rr.raw
                 FROM runs r
                 JOIN condition_sets cs ON cs.id = r.condition_set_id
                 LEFT JOIN run_raw rr ON rr.run_id = r.id
                 WHERE r.id = ?1",
            )
            .map_err(unreachable)?;
        let mut rows = statement.query(params![id.0]).map_err(unreachable)?;
        match rows.next().map_err(unreachable)? {
            Some(row) => {
                let cond_str = row
                    .get_ref(4)
                    .map_err(unreachable)?
                    .as_str()
                    .map_err(corrupt)?;
                let conditions = json::conditions_from_json(&parse(cond_str)?).map_err(corrupt)?;
                let obs_str = row
                    .get_ref(5)
                    .map_err(unreachable)?
                    .as_str()
                    .map_err(corrupt)?;
                let observations =
                    json::observations_from_json(&parse(obs_str)?).map_err(corrupt)?;
                Ok(Run {
                    id: RunId(row.get(0).map_err(unreachable)?),
                    data: RunData {
                        measurement: row.get(1).map_err(unreachable)?,
                        group: row.get(2).map_err(unreachable)?,
                        recorded_at_ms: row.get(3).map_err(unreachable)?,
                        conditions,
                        observations,
                        raw: row.get(6).map_err(unreachable)?,
                    },
                })
            }
            None => Err(StoreError::NotFound(id)),
        }
    }

    fn list(&self, filter: &Filter) -> Result<Vec<Run>, StoreError> {
        if filter.limit == Some(0) {
            return Ok(Vec::new());
        }
        let (runs, _) = self.list_with_stats(filter, ScanLimits::default())?;
        Ok(runs)
    }

    /// Reads the rows one at a time, so only the run being visited is held (ADR yufv). With a
    /// limit, the newest runs are wanted, oldest first, so they are read through `list`.
    fn scan(&self, filter: &Filter, visit: &mut dyn FnMut(&Run)) -> Result<(), StoreError> {
        if filter.limit == Some(0) {
            return Ok(());
        }
        let _ = self.scan_with_stats(filter, ScanLimits::default(), &mut |run| {
            visit(run);
            Ok(())
        })?;
        Ok(())
    }

    fn scan_with_stats(
        &self,
        filter: &Filter,
        limits: ScanLimits,
        visit: &mut dyn FnMut(&Run) -> Result<(), StoreError>,
    ) -> Result<ScanStats, StoreError> {
        if filter.limit.is_some() {
            let (runs, stats) = self.list_with_stats(filter, limits)?;
            for run in &runs {
                visit(run)?;
            }
            return Ok(stats);
        }
        self.each_bounded(filter, limits, false, &mut |run| visit(&run))
    }

    fn list_with_stats(
        &self,
        filter: &Filter,
        limits: ScanLimits,
    ) -> Result<(Vec<Run>, ScanStats), StoreError> {
        let mut runs = Vec::new();
        let mut retained_bytes = 0usize;
        let newest_first = filter.limit.is_some();
        let stats = self.each_bounded(filter, limits, newest_first, &mut |run| {
            retained_bytes = retained_bytes.saturating_add(run.approx_bytes());
            limits.check_memory(retained_bytes)?;
            runs.push(run);
            Ok(())
        })?;
        if newest_first {
            runs.reverse();
        }
        Ok((runs, stats))
    }

    fn tags_of(&self, id: RunId) -> Result<BTreeSet<String>, StoreError> {
        check_all(&self.conn, &[id])?;
        let mut statement = self
            .conn
            .prepare_cached("SELECT tag FROM tags WHERE run_id = ?1 ORDER BY tag")
            .map_err(unreachable)?;
        let tags = statement
            .query_map(params![id.0], |row| row.get::<_, String>(0))
            .map_err(unreachable)?
            .collect::<Result<BTreeSet<_>, _>>()
            .map_err(unreachable)?;
        Ok(tags)
    }

    fn tags_of_many(&self, ids: &[RunId]) -> Result<BTreeMap<RunId, BTreeSet<String>>, StoreError> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut ids_json = String::with_capacity(ids.len() * 6 + 2);
        ids_json.push('[');
        for (index, id) in ids.iter().enumerate() {
            if index > 0 {
                ids_json.push(',');
            }
            let _ = write!(ids_json, "{}", id.0);
        }
        ids_json.push(']');
        let mut statement = self
            .conn
            .prepare_cached(
                "SELECT t.run_id, t.tag
                 FROM tags t
                 JOIN json_each(?1) j ON t.run_id = j.value
                 ORDER BY t.run_id, t.tag",
            )
            .map_err(unreachable)?;
        let mut rows = statement.query(params![ids_json]).map_err(unreachable)?;
        let mut result: BTreeMap<RunId, BTreeSet<String>> = BTreeMap::new();
        while let Some(row) = rows.next().map_err(unreachable)? {
            let id = RunId(row.get(0).map_err(unreachable)?);
            let tag: String = row.get(1).map_err(unreachable)?;
            result.entry(id).or_default().insert(tag);
        }
        Ok(result)
    }

    fn latest_batch(&self, filter: &Filter) -> Result<Option<String>, StoreError> {
        if filter.limit.is_some() {
            let runs = self.list(filter)?;
            return Ok(poet_eval::workflow::latest_batch(&runs));
        }
        // Fast O(1) / O(batches) path when no per-run filter (group, conditions, without_tags) is set.
        if filter.group.is_none() && filter.conditions.is_empty() && filter.without_tags.is_empty()
        {
            return if let Some(measurement) = &filter.measurement {
                let mut stmt = self
                    .conn
                    .prepare_cached(
                        "SELECT batch_id
                         FROM batches
                         WHERE measurement = ?1
                         ORDER BY last_ms DESC, last_run_id DESC
                         LIMIT 1",
                    )
                    .map_err(classify_sqlite_error)?;
                stmt.query_row([measurement], |row| row.get(0))
                    .optional()
                    .map_err(classify_sqlite_error)
            } else {
                let mut stmt = self
                    .conn
                    .prepare_cached(
                        "SELECT batch_id
                         FROM batches
                         ORDER BY last_ms DESC, last_run_id DESC
                         LIMIT 1",
                    )
                    .map_err(classify_sqlite_error)?;
                stmt.query_row([], |row| row.get(0))
                    .optional()
                    .map_err(classify_sqlite_error)
            };
        }
        let (where_sql, values) = build_where(filter, true);
        let sql = format!(
            "SELECT r.batch_id
             FROM runs r{where_sql}
             ORDER BY r.recorded_at_ms DESC, r.id DESC
             LIMIT 1"
        );
        let mut statement = self.conn.prepare(&sql).map_err(classify_sqlite_error)?;
        statement
            .query_row(params_from_iter(values.iter()), |row| row.get(0))
            .optional()
            .map_err(classify_sqlite_error)
    }
}
