//! SQLite adapter of the store port. One file holds every run. Nothing is overwritten. [`locate_store`]
//! finds the store of a project in its workspace.

// Every public item is documented: a product that depends on ledgerbook reads this API in rustdoc.
#![warn(missing_docs)]

mod workspace;

pub use workspace::{locate_existing_store, locate_store, WorkspaceStore, FILE_NAME, PRODUCT};

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Display, Write as _};
use std::marker::PhantomData;
use std::path::Path;
use std::time::Duration;

use ledgerbook::domain::{check_name, Run, RunData, RunId};
use ledgerbook::error::StoreError;
use ledgerbook::store::{Filter, ReadStore, RunStore, ScanLimits, ScanStats};
use ledgerbook_json as json;
use rusqlite::{
    params, params_from_iter, Connection, ErrorCode, OptionalExtension, TransactionBehavior,
};
use serde_json::Value as Json;

/// Wait up to five seconds when another reader or writer holds a SQLite lock.
const BUSY_TIMEOUT: Duration = Duration::from_millis(5_000);

/// The schema this build reads and writes. A newer file is refused, never changed. Version 2 adds the
/// table of tags (ADR yufv); a file of version 1 is upgraded in place, and keeps every run.
const SCHEMA_VERSION: i64 = 2;

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS reserved_batches (id TEXT PRIMARY KEY NOT NULL);
    CREATE TABLE IF NOT EXISTS runs (
        id             INTEGER PRIMARY KEY AUTOINCREMENT,
        measurement    TEXT NOT NULL,
        grp            TEXT,
        recorded_at_ms INTEGER NOT NULL,
        conditions     TEXT NOT NULL,
        observations   TEXT NOT NULL,
        raw            TEXT
    );
    CREATE INDEX IF NOT EXISTS runs_by_measurement ON runs (measurement, grp);
    CREATE INDEX IF NOT EXISTS runs_by_measurement_id ON runs (measurement, id);
    CREATE INDEX IF NOT EXISTS runs_by_batch ON runs (json_extract(conditions, '$.batch'))
        WHERE json_extract(conditions, '$.batch') IS NOT NULL;
    CREATE TABLE IF NOT EXISTS tags (
        run_id INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
        tag    TEXT NOT NULL,
        PRIMARY KEY (run_id, tag)
    );
";

const COLUMNS: &str = "id, measurement, grp, recorded_at_ms, conditions, observations, raw";

/// Create a new store file atomically with mode `0o600` (ADR tgwx) on Unix before SQLite opens it.
/// An existing file is untouched so its permissions stay intact.
#[cfg(unix)]
fn create_private_if_missing(path: &Path) -> Result<(), StoreError> {
    use std::fs::OpenOptions;
    use std::os::unix::fs::OpenOptionsExt;
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(StoreError::Unreachable(format!(
            "{}: {error}",
            path.display()
        ))),
    }
}

#[cfg(not(unix))]
fn create_private_if_missing(_: &Path) -> Result<(), StoreError> {
    Ok(())
}

/// Marker for a read-write [`SqliteStore`].
pub struct ReadWrite;

/// Marker for a read-only [`SqliteStore`] opened via [`SqliteStore::inspect`].
pub struct ReadOnly;

/// A read-only snapshot store opened via [`SqliteStore::inspect`].
///
/// Write operations are unavailable at compile time:
///
/// ```compile_fail
/// use std::path::Path;
/// use ledgerbook::store::RunStore;
/// use ledgerbook_sqlite::SqliteStore;
///
/// fn cannot_write(path: &Path) {
///     let mut store = SqliteStore::inspect(path).unwrap();
///     let _ = store.delete(&[]);
/// }
/// ```
pub type InspectStore = SqliteStore<ReadOnly>;

/// A store in one SQLite file. Defaults to [`ReadWrite`]; [`SqliteStore::inspect`] returns
/// [`InspectStore`] (`SqliteStore<ReadOnly>`), which exposes only read operations.
pub struct SqliteStore<M = ReadWrite> {
    conn: Connection,
    _mode: PhantomData<M>,
}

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
        candidate: &ledgerbook::workflow::Batch,
    ) -> Result<String, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(unreachable)?;
        for offset in 0..=u16::MAX {
            let id = ledgerbook::workflow::batch_candidate(now_ms, candidate.seed, offset);
            let changed=tx.execute("INSERT OR IGNORE INTO reserved_batches(id) SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM runs WHERE json_extract(conditions,'$.batch')=?1)",[&id]).map_err(unreachable)?;
            if changed == 1 {
                tx.commit().map_err(unreachable)?;
                return Ok(id);
            }
        }
        Err(StoreError::Unreachable(
            "no batch identifiers left in this UTC second".into(),
        ))
    }

    /// Opens the file, creating it and its schema when it does not exist.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        create_private_if_missing(path)?;
        let conn = Connection::open(path).map_err(unreachable)?;
        Self::with_connection(conn, true)
    }

    /// A store that lives in memory and is gone when it is dropped. For tests.
    pub fn in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory().map_err(unreachable)?;
        Self::with_connection(conn, false)
    }

    fn with_connection(mut conn: Connection, is_file: bool) -> Result<Self, StoreError> {
        conn.busy_timeout(BUSY_TIMEOUT).map_err(unreachable)?;
        let found: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(classify_sqlite_error)?;
        if found < 0 {
            return Err(StoreError::CorruptData(format!(
                "invalid schema version {found}"
            )));
        }
        if found > SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchema {
                found,
                supported: SCHEMA_VERSION,
            });
        }
        conn.pragma_update(None, "foreign_keys", true)
            .map_err(unreachable)?;
        if is_file {
            conn.pragma_update(None, "synchronous", "NORMAL")
                .map_err(unreachable)?;
            let journal_mode: String = conn
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .map_err(unreachable)?;
            if !journal_mode.eq_ignore_ascii_case("wal") {
                conn.pragma_update(None, "journal_mode", "WAL")
                    .map_err(unreachable)?;
            }
        }
        if found == SCHEMA_VERSION && has_required_schema(&conn)? {
            return Ok(Self {
                conn,
                _mode: PhantomData,
            });
        }
        let transaction = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(unreachable)?;
        transaction.execute_batch(SCHEMA).map_err(unreachable)?;
        transaction
            .prepare(&format!("SELECT {COLUMNS} FROM runs LIMIT 0"))
            .map_err(classify_sqlite_error)?;
        transaction
            .prepare("SELECT run_id, tag FROM tags LIMIT 0")
            .map_err(classify_sqlite_error)?;
        transaction
            .prepare("SELECT id FROM reserved_batches LIMIT 0")
            .map_err(classify_sqlite_error)?;
        transaction
            .pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(unreachable)?;
        transaction.commit().map_err(unreachable)?;
        Ok(Self {
            conn,
            _mode: PhantomData,
        })
    }

    fn write_tx<T>(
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

impl SqliteStore<ReadOnly> {
    /// Open an existing store without initialization, migration or permission changes.
    /// One `BEGIN DEFERRED` read transaction pins all subsequent queries to the same snapshot.
    pub fn inspect(path: &Path) -> Result<InspectStore, StoreError> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| StoreError::Unreachable(format!("{}: {e}", path.display())))?;
        conn.busy_timeout(BUSY_TIMEOUT).map_err(unreachable)?;
        conn.pragma_update(None, "query_only", true)
            .map_err(unreachable)?;
        conn.execute_batch("BEGIN DEFERRED").map_err(unreachable)?;
        let found: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(classify_sqlite_error)?;
        if found < 0 {
            return Err(StoreError::CorruptData(format!(
                "invalid schema version {found}"
            )));
        }
        if found != SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchema {
                found,
                supported: SCHEMA_VERSION,
            });
        }
        conn.prepare(&format!("SELECT {COLUMNS} FROM runs LIMIT 0"))
            .map_err(classify_sqlite_error)?;
        conn.prepare("SELECT run_id, tag FROM tags LIMIT 0")
            .map_err(classify_sqlite_error)?;
        Ok(Self {
            conn,
            _mode: PhantomData,
        })
    }
}

impl<M> SqliteStore<M> {
    /// Execute a multi-query read workflow inside one consistent `BEGIN DEFERRED` read snapshot.
    /// On [`InspectStore`] the connection already holds a single read transaction, so `work` runs
    /// directly inside that pinned snapshot.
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
    /// Count a job without materializing its observations, tags or raw output.
    /// Like the ordinary summary, only an explicit false flag marks a failure.
    pub fn batch_counts(&self, id: &str) -> Result<(usize, usize), StoreError> {
        let (total,failed):(usize,usize)=self.conn.query_row(
            "SELECT count(*), coalesce(sum(EXISTS(SELECT 1 FROM json_each(runs.observations) o
            WHERE json_extract(o.value,'$.name')='completed' AND json_extract(o.value,'$.kind')='flag'
            AND json_type(o.value,'$.value')='false')),0) FROM runs WHERE json_extract(conditions,'$.batch')=?1",
            [id],|row|Ok((row.get(0)?,row.get(1)?))).map_err(classify_sqlite_error)?;
        Ok((total - failed, failed))
    }

    /// Look up an exact batch identifier without loading observations or raw data.
    pub fn contains_batch(&self, id: &str) -> Result<bool, StoreError> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE json_extract(conditions,'$.batch')=?1)",
                [id],
                |row| row.get(0),
            )
            .map_err(classify_sqlite_error)
    }

    /// Fetch one run by id. Equivalent to [`ReadStore::get`].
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

    /// Streams candidate rows matching `filter`, tracking [`ScanStats`] and enforcing `limits`.
    /// When `filter.limit` is set, stops after detecting whether one extra matching row exists
    /// (`stats.truncated = true`) without decoding that extra row's observations or raw payload.
    fn each_bounded(
        &self,
        filter: &Filter,
        limits: ScanLimits,
        newest_first: bool,
        take: &mut dyn FnMut(Run) -> Result<(), StoreError>,
    ) -> Result<ScanStats, StoreError> {
        let order = if newest_first { "DESC" } else { "ASC" };
        let (where_sql, values) = build_where(filter, false);
        let sql = format!("SELECT {COLUMNS} FROM runs{where_sql} ORDER BY id {order}");
        let mut statement = self.conn.prepare(&sql).map_err(classify_sqlite_error)?;
        let mut rows = statement
            .query(params_from_iter(values.iter()))
            .map_err(classify_sqlite_error)?;
        let mut stats = ScanStats::default();
        while let Some(row) = rows.next().map_err(classify_sqlite_error)? {
            stats.scanned += 1;
            limits.check_scanned(stats.scanned)?;
            let Some(conditions) = row_matching_conditions(row, filter)? else {
                continue;
            };
            if let Some(limit) = filter.limit {
                if stats.matched >= limit {
                    stats.truncated = true;
                    break;
                }
            }
            stats.matched += 1;
            limits.check_matched(stats.matched)?;
            let run = decode_run_with_conditions(row, conditions)?;
            take(run)?;
        }
        Ok(stats)
    }
}

fn row_matching_conditions(
    row: &rusqlite::Row<'_>,
    filter: &Filter,
) -> Result<Option<ledgerbook::domain::Conditions>, StoreError> {
    let conditions_str = row
        .get_ref(4)
        .map_err(unreachable)?
        .as_str()
        .map_err(corrupt)?;
    let conditions = json::conditions_from_json(&parse(conditions_str)?).map_err(corrupt)?;
    if !filter.matches_conditions(&conditions) {
        return Ok(None);
    }
    Ok(Some(conditions))
}

fn decode_run_with_conditions(
    row: &rusqlite::Row<'_>,
    conditions: ledgerbook::domain::Conditions,
) -> Result<Run, StoreError> {
    let observations_str = row
        .get_ref(5)
        .map_err(unreachable)?
        .as_str()
        .map_err(corrupt)?;
    let observations = json::observations_from_json(&parse(observations_str)?).map_err(corrupt)?;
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

fn build_where(filter: &Filter, require_batch_present: bool) -> (String, Vec<String>) {
    let mut clauses = Vec::new();
    let mut values = Vec::new();
    if let Some(measurement) = &filter.measurement {
        values.push(measurement.clone());
        clauses.push(format!("measurement = ?{}", values.len()));
    }
    if let Some(group) = &filter.group {
        values.push(group.clone());
        clauses.push(format!("grp = ?{}", values.len()));
    }
    if let Some(batch) = filter.conditions.get(ledgerbook::workflow::BATCH) {
        values.push(batch.clone());
        clauses.push(format!(
            "json_extract(conditions, '$.batch') = ?{}",
            values.len()
        ));
    } else if require_batch_present {
        clauses.push("json_extract(conditions, '$.batch') IS NOT NULL".to_string());
    }
    if !filter.without_tags.is_empty() {
        let unique: BTreeSet<&str> = filter.without_tags.iter().map(String::as_str).collect();
        for tag in unique {
            values.push(tag.to_string());
            clauses.push(format!(
                "NOT EXISTS (SELECT 1 FROM tags WHERE tags.run_id = runs.id AND tags.tag = ?{})",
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

fn row_to_run(row: &rusqlite::Row<'_>, filter: &Filter) -> Result<Option<Run>, StoreError> {
    let Some(conditions) = row_matching_conditions(row, filter)? else {
        return Ok(None);
    };
    decode_run_with_conditions(row, conditions).map(Some)
}

fn parse(text: &str) -> Result<Json, StoreError> {
    serde_json::from_str(text).map_err(corrupt)
}

fn corrupt(error: impl Display) -> StoreError {
    StoreError::CorruptData(error.to_string())
}

fn unreachable(error: rusqlite::Error) -> StoreError {
    StoreError::Unreachable(error.to_string())
}

fn is_transient_or_io(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(err, _)
            if matches!(
                err.code,
                ErrorCode::DatabaseBusy
                    | ErrorCode::DatabaseLocked
                    | ErrorCode::DiskFull
                    | ErrorCode::SystemIoFailure
                    | ErrorCode::CannotOpen
                    | ErrorCode::ReadOnly
                    | ErrorCode::PermissionDenied
                    | ErrorCode::OperationInterrupted
                    | ErrorCode::OutOfMemory
            )
    )
}

fn classify_sqlite_error(error: rusqlite::Error) -> StoreError {
    if is_transient_or_io(&error) {
        unreachable(error)
    } else {
        corrupt(error)
    }
}

fn has_required_schema(conn: &Connection) -> Result<bool, StoreError> {
    for sql in [
        format!("SELECT {COLUMNS} FROM runs LIMIT 0"),
        "SELECT run_id, tag FROM tags LIMIT 0".into(),
        "SELECT id FROM reserved_batches LIMIT 0".into(),
    ] {
        match conn.prepare(&sql) {
            Ok(_) => {}
            Err(error) if is_transient_or_io(&error) => return Err(unreachable(error)),
            Err(_) => return Ok(false),
        }
    }
    let indexes: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master
             WHERE type = 'index'
               AND name IN ('runs_by_measurement', 'runs_by_measurement_id', 'runs_by_batch')",
            [],
            |row| row.get(0),
        )
        .map_err(classify_sqlite_error)?;
    Ok(indexes == 3)
}

impl<M> ReadStore for SqliteStore<M> {
    fn get(&self, id: RunId) -> Result<Run, StoreError> {
        let mut statement = self
            .conn
            .prepare_cached(&format!("SELECT {COLUMNS} FROM runs WHERE id = ?1"))
            .map_err(unreachable)?;
        let mut rows = statement.query(params![id.0]).map_err(unreachable)?;
        match rows.next().map_err(unreachable)? {
            Some(row) => row_to_run(row, &Filter::default())?.ok_or(StoreError::NotFound(id)),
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
            return Ok(ledgerbook::workflow::latest_batch(&runs));
        }
        let (where_sql, values) = build_where(filter, true);
        let sql = format!(
            "SELECT id, recorded_at_ms, conditions FROM runs{where_sql} ORDER BY recorded_at_ms DESC, id DESC"
        );
        let mut statement = self.conn.prepare(&sql).map_err(classify_sqlite_error)?;
        let mut rows = statement
            .query(params_from_iter(values.iter()))
            .map_err(classify_sqlite_error)?;
        while let Some(row) = rows.next().map_err(classify_sqlite_error)? {
            let conditions_str = row
                .get_ref(2)
                .map_err(unreachable)?
                .as_str()
                .map_err(corrupt)?;
            let conditions =
                json::conditions_from_json(&parse(conditions_str)?).map_err(corrupt)?;
            if !filter.matches_conditions(&conditions) {
                continue;
            }
            if let Some(batch) = conditions.get(ledgerbook::workflow::BATCH) {
                return Ok(Some(batch.clone()));
            }
        }
        Ok(None)
    }
}

impl RunStore for SqliteStore<ReadWrite> {
    /// Stores the run as given. Callers record through `ledgerbook::store::record`, which validates it.
    fn insert(&mut self, data: RunData) -> Result<RunId, StoreError> {
        let mut statement = self
            .conn
            .prepare_cached(
                "INSERT INTO runs (measurement, grp, recorded_at_ms, conditions, observations, raw)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .map_err(unreachable)?;
        statement
            .execute(params![
                data.measurement,
                data.group,
                data.recorded_at_ms,
                json::conditions_to_json(&data.conditions).to_string(),
                json::observations_to_json(&data.observations).to_string(),
                data.raw,
            ])
            .map_err(unreachable)?;
        Ok(RunId(self.conn.last_insert_rowid()))
    }

    fn delete(&mut self, ids: &[RunId]) -> Result<usize, StoreError> {
        self.write_tx(|tx| {
            check_all(tx, ids)?;
            let mut stmt = tx
                .prepare_cached("DELETE FROM runs WHERE id = ?1")
                .map_err(unreachable)?;
            let mut removed = 0;
            for id in ids {
                removed += stmt.execute(params![id.0]).map_err(unreachable)?;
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
fn check_all(conn: &Connection, ids: &[RunId]) -> Result<(), StoreError> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use ledgerbook_testkit::run_store_contract;

    #[test]
    fn the_sqlite_store_passes_the_store_contract() {
        run_store_contract(&mut SqliteStore::in_memory().unwrap());
    }

    #[test]
    fn excluded_observations_are_not_parsed_and_selected_corruption_is_reported() {
        let mut store = SqliteStore::in_memory().unwrap();
        let mut data = ledgerbook_testkit::number_run("m", None, 1.0);
        data.conditions.insert("cell".into(), "other".into());
        let id = store.insert(data).unwrap();
        store
            .conn
            .execute(
                "UPDATE runs SET observations = 'invalid' WHERE id = ?1",
                [id.0],
            )
            .unwrap();
        let mut filter = Filter::default();
        filter.conditions.insert("cell".into(), "wanted".into());
        assert!(store.list(&filter).unwrap().is_empty());
        filter.conditions.insert("cell".into(), "other".into());
        assert!(matches!(
            store.list(&filter),
            Err(StoreError::CorruptData(_))
        ));
        assert!(matches!(store.get(id), Err(StoreError::CorruptData(_))));
    }

    #[test]
    fn condition_filter_uses_literal_keys_and_checks_every_pair_before_limiting() {
        let mut store = SqliteStore::in_memory().unwrap();
        let mut ids = Vec::new();
        for (value, mode) in [
            ("α", "a"),
            ("a\0b", "a"),
            ("α", "b"),
            ("α", "a"),
            ("β", "a"),
        ] {
            let mut run = ledgerbook_testkit::number_run("m", Some("g"), 1.0);
            run.conditions.insert("a.b".into(), value.into());
            run.conditions.insert("mode".into(), mode.into());
            ids.push(store.insert(run).unwrap());
        }
        let mut filter = Filter {
            conditions: [("a.b".into(), "α".into()), ("mode".into(), "a".into())].into(),
            limit: Some(1),
            ..Filter::default()
        };
        assert_eq!(store.list(&filter).unwrap()[0].id, ids[3]);
        filter.limit = None;
        let mut seen = Vec::new();
        store.scan(&filter, &mut |run| seen.push(run.id)).unwrap();
        assert_eq!(seen, [ids[0], ids[3]]);
        filter.conditions.insert("a.b".into(), "a\0b".into());
        assert_eq!(store.list(&filter).unwrap()[0].id, ids[1]);
        filter.conditions.insert("missing".into(), "".into());
        assert!(store.list(&filter).unwrap().is_empty());
    }

    #[test]
    fn refusal_after_a_reviewed_write_rolls_back_the_whole_transaction() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("review.db");
        let mut store = SqliteStore::open(&path).unwrap();
        let id = store
            .insert(ledgerbook_testkit::number_run("m", None, 1.0))
            .unwrap();
        let result: Result<(), StoreError> = store.reviewed_write(|store| {
            store.delete(&[id])?;
            Err(StoreError::NotFound(id))
        });
        assert!(result.is_err());
        assert!(SqliteStore::inspect(&path).unwrap().get(id).is_ok());
    }

    #[test]
    fn batch_counts_match_full_summaries_with_and_without_completion() {
        let mut store = SqliteStore::in_memory().unwrap();
        for completed in [Some(false), None, Some(true)] {
            let mut run = ledgerbook_testkit::number_run("m", Some("a"), 1.0);
            run.conditions.insert("batch".into(), "same".into());
            if let Some(flag) = completed {
                run.observations.push(ledgerbook::domain::Observation {
                    name: "completed".into(),
                    value: ledgerbook::domain::Value::Flag(flag),
                });
            }
            store.insert(run).unwrap();
        }
        let runs = store.list(&Filter::default()).unwrap();
        assert_eq!(
            store.batch_counts("same").unwrap(),
            ledgerbook::summary::count_completed(&runs)
        );
        assert_eq!(store.batch_counts("other").unwrap(), (0, 0));
    }

    #[test]
    fn an_append_after_selecting_last_does_not_change_the_selection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("snapshot.db");
        let mut writer = SqliteStore::open(&path).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch("PRAGMA journal_mode=WAL")
            .unwrap();
        let mut run = ledgerbook_testkit::number_run("m", Some("a"), 1.0);
        run.conditions.insert("batch".into(), "first".into());
        writer.insert(run.clone()).unwrap();
        let reader = SqliteStore::inspect(&path).unwrap();
        let initial = reader.list(&Filter::default()).unwrap();
        assert_eq!(
            ledgerbook::workflow::latest_batch(&initial).as_deref(),
            Some("first")
        );
        run.conditions.insert("batch".into(), "second".into());
        writer.insert(run).unwrap();
        assert_eq!(reader.list(&Filter::default()).unwrap(), initial);
        assert_eq!(writer.list(&Filter::default()).unwrap().len(), 2);
    }

    #[test]
    fn a_file_keeps_its_runs_across_opens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sqlite-test.db");
        let id = {
            let mut store = SqliteStore::open(&path).unwrap();
            store
                .insert(ledgerbook_testkit::number_run("m", Some("g"), 1.5))
                .unwrap()
        };
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.get(id).unwrap().data.group.as_deref(), Some("g"));
    }

    /// A store of schema version 1, written before tags (ADR yufv), opens, keeps its runs, and takes
    /// tags; its version becomes 2.
    #[test]
    fn a_failed_schema_upgrade_is_rolled_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollback.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE runs (id INTEGER PRIMARY KEY); PRAGMA user_version=1;")
            .unwrap();
        drop(conn);
        assert!(SqliteStore::open(&path).is_err());
        let conn = Connection::open(&path).unwrap();
        assert_eq!(
            conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert!(conn.prepare("SELECT id FROM reserved_batches").is_err());
    }

    #[test]
    fn two_writers_cannot_claim_the_same_batch_even_before_recording() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reserve.db");
        let mut a = SqliteStore::open(&path).unwrap();
        let mut b = SqliteStore::open(&path).unwrap();
        let candidate = ledgerbook::workflow::new_batch(100, 5);
        let first = a.reserve_batch(100, &candidate).unwrap();
        let second = b.reserve_batch(100, &candidate).unwrap();
        assert_ne!(first, second);
        drop((a, b));
        let mut reopened = SqliteStore::open(&path).unwrap();
        let third = reopened.reserve_batch(100, &candidate).unwrap();
        assert_ne!(third, first);
        assert_ne!(third, second);
    }

    #[test]
    fn a_store_of_version_1_is_upgraded_and_keeps_its_runs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("upgrade-test.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE runs (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, measurement TEXT NOT NULL, grp TEXT,
                    recorded_at_ms INTEGER NOT NULL, conditions TEXT NOT NULL,
                    observations TEXT NOT NULL, raw TEXT);
                 INSERT INTO runs (measurement, grp, recorded_at_ms, conditions, observations)
                 VALUES ('m', 'g', 1, '{}', '[{\"name\":\"x\",\"kind\":\"flag\",\"value\":true}]');",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
        }
        let before = std::fs::read(&path).unwrap();
        assert!(matches!(
            SqliteStore::inspect(&path),
            Err(StoreError::UnsupportedSchema { found: 1, .. })
        ));
        assert_eq!(before, std::fs::read(&path).unwrap());
        let mut store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.list(&Filter::default()).unwrap().len(), 1);
        assert_eq!(store.tag(&[RunId(1)], "kept").unwrap(), 1);
        let version: i64 = store
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 2);
    }

    #[test]
    fn a_newer_schema_is_refused_not_changed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("schema-test.db");
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        let result = SqliteStore::open(&path);
        assert!(matches!(
            result,
            Err(StoreError::UnsupportedSchema {
                found: 99,
                supported: 2
            })
        ));
    }

    #[cfg(unix)]
    fn mode(path: &std::path::Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// A store file that ledgerbook creates is for its owner only (ADR tgwx).
    #[cfg(unix)]
    #[test]
    fn a_new_store_file_is_readable_by_its_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mode-new.db");
        drop(SqliteStore::open(&path).unwrap());
        assert_eq!(mode(&path), 0o600);
    }

    /// A file that was there before is not ledgerbook's to change.
    #[cfg(unix)]
    #[test]
    fn an_existing_store_file_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mode-old.db");
        drop(SqliteStore::open(&path).unwrap());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        drop(SqliteStore::open(&path).unwrap());
        assert_eq!(mode(&path), 0o644);
    }

    #[test]
    fn file_stores_enable_wal_normal_sync_and_busy_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pragmas.db");
        let store = SqliteStore::open(&path).unwrap();
        let journal: String = store
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        let sync: i64 = store
            .conn
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap();
        let timeout: i64 = store
            .conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal.to_ascii_lowercase(), "wal");
        assert_eq!(sync, 1, "synchronous = NORMAL");
        assert_eq!(timeout, BUSY_TIMEOUT.as_millis() as i64);

        let reader = SqliteStore::inspect(&path).unwrap();
        let inspect_timeout: i64 = reader
            .conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert_eq!(inspect_timeout, BUSY_TIMEOUT.as_millis() as i64);
    }

    #[test]
    fn opening_up_to_date_store_skips_writes_even_under_active_inspect() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("noop-open.db");
        {
            let mut store = SqliteStore::open(&path).unwrap();
            store
                .insert(ledgerbook_testkit::number_run("m", Some("a"), 1.0))
                .unwrap();
        }
        let reader = SqliteStore::inspect(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        let reopened = SqliteStore::open(&path).unwrap();
        assert_eq!(reopened.list(&Filter::default()).unwrap().len(), 1);
        assert_eq!(reader.list(&Filter::default()).unwrap().len(), 1);
        drop(reopened);
        assert_eq!(before, std::fs::read(&path).unwrap());
    }

    #[test]
    fn negative_user_version_is_refused_as_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("neg-version.db");
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", -1)
            .unwrap();
        assert!(matches!(
            SqliteStore::open(&path),
            Err(StoreError::CorruptData(_))
        ));
        assert!(matches!(
            SqliteStore::inspect(&path),
            Err(StoreError::CorruptData(_))
        ));
    }

    #[test]
    fn schema_v2_missing_reserved_batches_is_repaired_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing-reserved.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE runs (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, measurement TEXT NOT NULL, grp TEXT,
                    recorded_at_ms INTEGER NOT NULL, conditions TEXT NOT NULL,
                    observations TEXT NOT NULL, raw TEXT);
                 CREATE TABLE tags (
                    run_id INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
                    tag TEXT NOT NULL, PRIMARY KEY (run_id, tag));
                 PRAGMA user_version = 2;",
            )
            .unwrap();
        }
        let mut store = SqliteStore::open(&path).unwrap();
        let candidate = ledgerbook::workflow::new_batch(100, 1);
        assert!(store.reserve_batch(100, &candidate).is_ok());
    }

    #[test]
    fn batch_queries_distinguish_corrupt_json_from_busy_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("classify.db");
        let mut store = SqliteStore::open(&path).unwrap();
        let id = store
            .insert(ledgerbook_testkit::number_run("m", Some("a"), 1.0))
            .unwrap();
        // Drop the partial expression index before simulating an on-disk
        // corrupt JSON payload; otherwise SQLite rejects the test's UPDATE
        // while maintaining `runs_by_batch`.
        store.conn.execute("DROP INDEX runs_by_batch", []).unwrap();
        store
            .conn
            .execute(
                "UPDATE runs SET conditions = '{broken' WHERE id = ?1",
                [id.0],
            )
            .unwrap();
        assert!(matches!(
            store.batch_counts("b1"),
            Err(StoreError::CorruptData(_))
        ));
        assert!(matches!(
            store.contains_batch("b1"),
            Err(StoreError::CorruptData(_))
        ));

        let busy_err = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            Some("database is locked".into()),
        );
        assert!(matches!(
            classify_sqlite_error(busy_err),
            StoreError::Unreachable(_)
        ));
    }

    #[test]
    fn concurrent_inspect_readers_and_writers_succeed_without_busy() {
        use std::sync::{Arc, Barrier};
        let dir = tempfile::tempdir().unwrap();
        let path = Arc::new(dir.path().join("contention.db"));
        {
            let mut store = SqliteStore::open(&path).unwrap();
            for i in 0..5 {
                let mut run = ledgerbook_testkit::number_run("m", Some("g"), i as f64);
                run.conditions.insert("batch".into(), "seed".into());
                store.insert(run).unwrap();
            }
        }
        let threads = 6;
        let barrier = Arc::new(Barrier::new(threads));
        let mut handles = Vec::new();
        for worker in 0..threads {
            let path = Arc::clone(&path);
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                if worker % 2 == 0 {
                    for _ in 0..20 {
                        let reader = SqliteStore::inspect(&path).unwrap();
                        let listed = reader.list(&Filter::default()).unwrap();
                        assert!(!listed.is_empty());
                        let _ = reader.batch_counts("seed").unwrap();
                        let _ = reader.contains_batch("seed").unwrap();
                    }
                } else {
                    for iter in 0..15 {
                        let mut store = SqliteStore::open(&path).unwrap();
                        let mut run = ledgerbook_testkit::number_run(
                            "m",
                            Some("w"),
                            (worker * 100 + iter) as f64,
                        );
                        run.conditions.insert("batch".into(), format!("b-{worker}"));
                        let id = store.insert(run).unwrap();
                        store.tag(&[id], "checked").unwrap();
                        store.untag(&[id], "checked").unwrap();
                        if iter % 3 == 0 {
                            store.delete(&[id]).unwrap();
                        }
                    }
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
    }

    fn explain_plan(conn: &Connection, sql: &str, values: &[String]) -> Vec<String> {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        stmt.query_map(params_from_iter(values.iter()), |row| {
            row.get::<_, String>(3)
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
    }

    #[test]
    fn explain_query_plan_uses_indexes_without_temp_btree() {
        let store = SqliteStore::in_memory().unwrap();

        // 1. measurement only -> runs_by_measurement_id, no temp B-tree
        let f_meas = Filter {
            measurement: Some("m".into()),
            ..Filter::default()
        };
        let (w, v) = build_where(&f_meas, false);
        let plan = explain_plan(
            &store.conn,
            &format!("SELECT {COLUMNS} FROM runs{w} ORDER BY id DESC"),
            &v,
        );
        let joined = plan.join(" | ");
        assert!(joined.contains("runs_by_measurement_id"), "{joined}");
        assert!(!joined.contains("TEMP B-TREE"), "{joined}");

        // 2. measurement + group -> runs_by_measurement, no temp B-tree
        let f_mg = Filter {
            measurement: Some("m".into()),
            group: Some("g".into()),
            ..Filter::default()
        };
        let (w, v) = build_where(&f_mg, false);
        let plan = explain_plan(
            &store.conn,
            &format!("SELECT {COLUMNS} FROM runs{w} ORDER BY id ASC"),
            &v,
        );
        let joined = plan.join(" | ");
        assert!(joined.contains("runs_by_measurement"), "{joined}");
        assert!(!joined.contains("TEMP B-TREE"), "{joined}");

        // 3. batch filter -> runs_by_batch, no temp B-tree
        let f_batch = Filter {
            conditions: [("batch".into(), "b1".into())].into(),
            ..Filter::default()
        };
        let (w, v) = build_where(&f_batch, false);
        let plan = explain_plan(
            &store.conn,
            &format!("SELECT {COLUMNS} FROM runs{w} ORDER BY id DESC"),
            &v,
        );
        let joined = plan.join(" | ");
        assert!(joined.contains("runs_by_batch"), "{joined}");
        assert!(!joined.contains("TEMP B-TREE"), "{joined}");

        // 4. without_tags -> NOT EXISTS uses tags PK covering index
        let f_untagged = Filter {
            measurement: Some("m".into()),
            without_tags: vec!["bad".into()],
            ..Filter::default()
        };
        let (w, v) = build_where(&f_untagged, false);
        let plan = explain_plan(
            &store.conn,
            &format!("SELECT {COLUMNS} FROM runs{w} ORDER BY id ASC"),
            &v,
        );
        let joined = plan.join(" | ");
        assert!(joined.contains("COVERING INDEX"), "{joined}");
        assert!(!joined.contains("TEMP B-TREE"), "{joined}");

        // 5. tags_of_many -> single batched query using tags PK covering index
        let plan = explain_plan(
            &store.conn,
            "SELECT t.run_id, t.tag FROM tags t JOIN json_each(?1) j ON t.run_id = j.value ORDER BY t.run_id, t.tag",
            &["[1,2,3]".into()],
        );
        let joined = plan.join(" | ");
        assert!(joined.contains("COVERING INDEX"), "{joined}");
    }

    #[test]
    fn latest_batch_matches_workflow_and_ignores_observations_and_raw() {
        let mut store = SqliteStore::in_memory().unwrap();
        for (at, batch, group, env) in [
            (10, Some("b1"), "a", "x"),
            (30, Some("b2"), "b", "x"),
            (20, Some("b3"), "a", "y"),
            (30, Some("b4"), "a", "x"),
            (40, None, "a", "x"),
        ] {
            let mut run = ledgerbook_testkit::number_run("m", Some(group), 1.0);
            run.recorded_at_ms = at;
            run.conditions.insert("env".into(), env.into());
            if let Some(batch) = batch {
                run.conditions.insert("batch".into(), batch.into());
            }
            store.insert(run).unwrap();
        }
        // Corrupt observations on every row: latest_batch must not decode observations.
        store
            .conn
            .execute("UPDATE runs SET observations = 'invalid'", [])
            .unwrap();
        let all = Filter {
            measurement: Some("m".into()),
            ..Filter::default()
        };
        assert_eq!(store.latest_batch(&all).unwrap().as_deref(), Some("b4"));
        let only_b = Filter {
            measurement: Some("m".into()),
            group: Some("b".into()),
            ..Filter::default()
        };
        assert_eq!(store.latest_batch(&only_b).unwrap().as_deref(), Some("b2"));
        let only_y = Filter {
            measurement: Some("m".into()),
            conditions: [("env".into(), "y".into())].into(),
            ..Filter::default()
        };
        assert_eq!(store.latest_batch(&only_y).unwrap().as_deref(), Some("b3"));
        store.tag(&[RunId(4)], "skip").unwrap();
        let without_skip = Filter {
            measurement: Some("m".into()),
            without_tags: vec!["skip".into()],
            ..Filter::default()
        };
        assert_eq!(
            store.latest_batch(&without_skip).unwrap().as_deref(),
            Some("b2")
        );
    }

    #[test]
    fn tags_of_many_and_delete_cascade_behave_accurately() {
        let mut store = SqliteStore::in_memory().unwrap();
        let id1 = store
            .insert(ledgerbook_testkit::number_run("m", Some("a"), 1.0))
            .unwrap();
        let id2 = store
            .insert(ledgerbook_testkit::number_run("m", Some("a"), 2.0))
            .unwrap();
        let id3 = store
            .insert(ledgerbook_testkit::number_run("m", Some("a"), 3.0))
            .unwrap();
        store.tag(&[id1, id3], "alpha").unwrap();
        store.tag(&[id1], "beta").unwrap();
        let many = store.tags_of_many(&[id1, id2, id3]).unwrap();
        assert_eq!(
            many.get(&id1).unwrap(),
            &BTreeSet::from(["alpha".to_string(), "beta".to_string()])
        );
        assert!(!many.contains_key(&id2));
        assert_eq!(
            many.get(&id3).unwrap(),
            &BTreeSet::from(["alpha".to_string()])
        );
        assert!(store.tags_of_many(&[]).unwrap().is_empty());

        // Deleting id1 cascades its tags automatically via ON DELETE CASCADE.
        assert_eq!(store.delete(&[id1]).unwrap(), 1);
        let remaining_tags: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM tags WHERE run_id = ?1",
                [id1.0],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining_tags, 0);
    }

    #[test]
    fn inspect_pins_consistent_read_snapshot_under_concurrent_writes() {
        use std::sync::{Arc, Barrier};

        let dir = tempfile::tempdir().unwrap();
        let path = Arc::new(dir.path().join("snapshot.db"));
        let mut seed_ids = Vec::new();
        {
            let mut store = SqliteStore::open(&path).unwrap();
            for i in 0..8 {
                let mut run = ledgerbook_testkit::number_run("m", Some("g"), i as f64);
                run.recorded_at_ms = 100 + i;
                run.conditions.insert("batch".into(), "b1".into());
                seed_ids.push(store.insert(run).unwrap());
            }
            store.tag(&[seed_ids[0], seed_ids[1]], "pinned").unwrap();
        }

        // Open one inspect() handle BEFORE concurrent writes mutate the store.
        let reader = SqliteStore::inspect(&path).unwrap();
        let start = Arc::new(Barrier::new(2));
        let done = Arc::new(Barrier::new(2));
        let writer_path = Arc::clone(&path);
        let writer_start = Arc::clone(&start);
        let writer_done = Arc::clone(&done);
        let delete_ids = vec![seed_ids[0], seed_ids[1]];

        let writer = std::thread::spawn(move || {
            writer_start.wait();
            let mut store = SqliteStore::open(&writer_path).unwrap();
            for i in 0..6 {
                let mut run = ledgerbook_testkit::number_run("m", Some("g"), 100.0 + i as f64);
                run.recorded_at_ms = 500 + i;
                run.conditions.insert("batch".into(), "b2".into());
                store.insert(run).unwrap();
            }
            let mut extra = ledgerbook_testkit::number_run("m", Some("g"), 99.0);
            extra.recorded_at_ms = 200;
            extra.conditions.insert("batch".into(), "b1".into());
            let extra_id = store.insert(extra).unwrap();
            store.tag(&[extra_id], "added_later").unwrap();
            store.delete(&delete_ids).unwrap();
            writer_done.wait();
        });

        start.wait();
        // Wait until the concurrent writer has committed all inserts, tags, and deletes.
        done.wait();
        writer.join().unwrap();

        // Every query through the pinned inspect() handle still sees the original snapshot.
        let filter = Filter {
            measurement: Some("m".into()),
            ..Filter::default()
        };
        assert_eq!(reader.latest_batch(&filter).unwrap().as_deref(), Some("b1"));
        assert!(!reader.contains_batch("b2").unwrap());
        assert_eq!(reader.batch_counts("b1").unwrap(), (8, 0));
        let (runs, stats) = reader
            .list_with_stats(&filter, ScanLimits::default())
            .unwrap();
        assert_eq!(runs.len(), 8);
        assert_eq!(
            stats,
            ScanStats {
                scanned: 8,
                matched: 8,
                truncated: false
            }
        );
        let tags = reader.tags_of_many(&seed_ids).unwrap();
        assert_eq!(tags.len(), 2);
        let overview = ledgerbook::overview::describe(&reader, &filter).unwrap();
        assert_eq!(overview.len(), 1);
        assert_eq!(overview[0].runs, 8);
        assert_eq!(overview[0].last_batch.as_deref(), Some("b1"));

        // A fresh inspect() handle sees the committed mutations.
        drop(reader);
        let after = SqliteStore::inspect(&path).unwrap();
        assert_eq!(after.latest_batch(&filter).unwrap().as_deref(), Some("b2"));
        assert!(after.contains_batch("b2").unwrap());
        assert_eq!(after.batch_counts("b1").unwrap(), (7, 0));
    }

    #[test]
    fn scan_with_stats_enforces_row_and_memory_bounds_and_reports_truncation() {
        let mut store = SqliteStore::in_memory().unwrap();
        for i in 0..20 {
            let mut run = ledgerbook_testkit::number_run("m", Some("g"), i as f64);
            run.conditions.insert(
                "kind".into(),
                if i % 2 == 0 { "even" } else { "odd" }.into(),
            );
            run.raw = Some("x".repeat(512));
            store.insert(run).unwrap();
        }
        let even_filter = Filter {
            measurement: Some("m".into()),
            conditions: [("kind".into(), "even".into())].into(),
            limit: Some(3),
            ..Filter::default()
        };
        let (runs, stats) = store
            .list_with_stats(&even_filter, ScanLimits::default())
            .unwrap();
        assert_eq!(runs.len(), 3);
        assert!(stats.truncated);
        assert_eq!(stats.matched, 3);
        assert!(stats.scanned > stats.matched);

        // Enforce scanned row guardrail.
        let scanned_err = store
            .list_with_stats(
                &Filter {
                    measurement: Some("m".into()),
                    ..Filter::default()
                },
                ScanLimits {
                    max_scanned_rows: Some(5),
                    ..ScanLimits::default()
                },
            )
            .unwrap_err();
        assert!(matches!(
            scanned_err,
            StoreError::LimitExceeded {
                kind: "scanned_rows",
                limit: 5,
                observed: 6,
                ..
            }
        ));

        // Enforce retained memory guardrail.
        let mem_err = store
            .list_with_stats(
                &Filter {
                    measurement: Some("m".into()),
                    ..Filter::default()
                },
                ScanLimits {
                    max_memory_bytes: Some(1_024),
                    ..ScanLimits::default()
                },
            )
            .unwrap_err();
        assert!(matches!(
            mem_err,
            StoreError::LimitExceeded {
                kind: "memory_bytes",
                limit: 1_024,
                ..
            }
        ));
    }
}
