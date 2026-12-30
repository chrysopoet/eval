//! SQLite adapter of the store port. One file holds every run. Nothing is overwritten. [`locate_store`]
//! finds the store of a project in its workspace.

// Every public item is documented: a product that depends on ledgerbook reads this API in rustdoc.
#![warn(missing_docs)]

mod workspace;

pub use workspace::{locate_existing_store, locate_store, WorkspaceStore, FILE_NAME, PRODUCT};

use std::collections::BTreeSet;
use std::fmt::Display;
use std::marker::PhantomData;
use std::path::Path;
use std::time::Duration;

use ledgerbook::domain::{check_name, Run, RunData, RunId};
use ledgerbook::error::StoreError;
use ledgerbook::store::{Filter, ReadStore, RunStore};
use ledgerbook_json as json;
use rusqlite::{params, Connection, ErrorCode, OptionalExtension, TransactionBehavior};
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
    /// One read transaction pins all subsequent queries to the same snapshot.
    pub fn inspect(path: &Path) -> Result<InspectStore, StoreError> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| StoreError::Unreachable(format!("{}: {e}", path.display())))?;
        conn.busy_timeout(BUSY_TIMEOUT).map_err(unreachable)?;
        conn.execute_batch("BEGIN").map_err(unreachable)?;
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

    /// Return the tags on one run. Equivalent to [`ReadStore::tags_of`].
    pub fn tags_of(&self, id: RunId) -> Result<BTreeSet<String>, StoreError> {
        <Self as ReadStore>::tags_of(self, id)
    }

    /// Gives each run that matches the filter to `take`, by id, the newest first when `newest_first`,
    /// until `take` returns false. The limit of the filter is the caller's to apply.
    fn each(
        &self,
        filter: &Filter,
        newest_first: bool,
        take: &mut dyn FnMut(Run) -> bool,
    ) -> Result<(), StoreError> {
        let order = if newest_first { "DESC" } else { "ASC" };
        let mut statement = self
            .conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM runs
                 WHERE (?1 IS NULL OR measurement = ?1) AND (?2 IS NULL OR grp = ?2)
                 ORDER BY id {order}"
            ))
            .map_err(unreachable)?;
        let rows = statement
            .query_map(params![filter.measurement, filter.group], read_row)
            .map_err(unreachable)?;
        let tagged = self.tagged_with(&filter.without_tags)?;
        for row in rows {
            let Some(run) = to_run(row.map_err(unreachable)?, filter)? else {
                continue;
            };
            if !tagged.contains(&run.id.0) && !take(run) {
                break;
            }
        }
        Ok(())
    }

    /// The ids of the runs that carry any of `tags`.
    fn tagged_with(&self, tags: &[String]) -> Result<BTreeSet<i64>, StoreError> {
        let mut found = BTreeSet::new();
        let mut statement = self
            .conn
            .prepare("SELECT run_id FROM tags WHERE tag = ?1")
            .map_err(unreachable)?;
        for tag in tags {
            let ids = statement
                .query_map(params![tag], |row| row.get::<_, i64>(0))
                .map_err(unreachable)?;
            for id in ids {
                found.insert(id.map_err(unreachable)?);
            }
        }
        Ok(found)
    }
}

type Row = (
    i64,
    String,
    Option<String>,
    i64,
    String,
    String,
    Option<String>,
);

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
    ))
}

fn to_run(
    (id, measurement, group, recorded_at_ms, conditions, observations, raw): Row,
    filter: &Filter,
) -> Result<Option<Run>, StoreError> {
    let conditions = json::conditions_from_json(&parse(&conditions)?).map_err(corrupt)?;
    if !filter.matches_conditions(&conditions) {
        return Ok(None);
    }
    let observations = json::observations_from_json(&parse(&observations)?).map_err(corrupt)?;
    Ok(Some(Run {
        id: RunId(id),
        data: RunData {
            measurement,
            group,
            recorded_at_ms,
            conditions,
            observations,
            raw,
        },
    }))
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
    Ok(true)
}

impl<M> ReadStore for SqliteStore<M> {
    fn get(&self, id: RunId) -> Result<Run, StoreError> {
        let row = self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM runs WHERE id = ?1"),
                params![id.0],
                read_row,
            )
            .optional()
            .map_err(unreachable)?;
        match row {
            Some(row) => to_run(row, &Filter::default())?.ok_or(StoreError::NotFound(id)),
            None => Err(StoreError::NotFound(id)),
        }
    }

    fn list(&self, filter: &Filter) -> Result<Vec<Run>, StoreError> {
        // With a limit the newest are read first and reading stops at the limit, so no more runs
        // are held than are returned. They are put back in time order at the end.
        let mut runs = Vec::new();
        if filter.limit == Some(0) {
            return Ok(runs);
        }
        self.each(filter, filter.limit.is_some(), &mut |run| {
            runs.push(run);
            filter.limit.is_none_or(|limit| runs.len() < limit)
        })?;
        if filter.limit.is_some() {
            runs.reverse();
        }
        Ok(runs)
    }

    /// Reads the rows one at a time, so only the run being visited is held (ADR yufv). With a
    /// limit, the newest runs are wanted, oldest first, so they are read through `list`.
    fn scan(&self, filter: &Filter, visit: &mut dyn FnMut(&Run)) -> Result<(), StoreError> {
        if filter.limit.is_some() {
            for run in self.list(filter)? {
                visit(&run);
            }
            return Ok(());
        }
        self.each(filter, false, &mut |run| {
            visit(&run);
            true
        })
    }

    fn tags_of(&self, id: RunId) -> Result<BTreeSet<String>, StoreError> {
        check_all(&self.conn, &[id])?;
        let mut statement = self
            .conn
            .prepare("SELECT tag FROM tags WHERE run_id = ?1 ORDER BY tag")
            .map_err(unreachable)?;
        let tags = statement
            .query_map(params![id.0], |row| row.get::<_, String>(0))
            .map_err(unreachable)?
            .collect::<Result<BTreeSet<_>, _>>()
            .map_err(unreachable)?;
        Ok(tags)
    }
}

impl RunStore for SqliteStore<ReadWrite> {
    /// Stores the run as given. Callers record through `ledgerbook::store::record`, which validates it.
    fn insert(&mut self, data: RunData) -> Result<RunId, StoreError> {
        self.conn
            .execute(
                "INSERT INTO runs (measurement, grp, recorded_at_ms, conditions, observations, raw)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    data.measurement,
                    data.group,
                    data.recorded_at_ms,
                    json::conditions_to_json(&data.conditions).to_string(),
                    json::observations_to_json(&data.observations).to_string(),
                    data.raw,
                ],
            )
            .map_err(unreachable)?;
        Ok(RunId(self.conn.last_insert_rowid()))
    }

    fn delete(&mut self, ids: &[RunId]) -> Result<usize, StoreError> {
        self.write_tx(|tx| {
            check_all(tx, ids)?;
            let mut removed = 0;
            for id in ids {
                tx.execute("DELETE FROM tags WHERE run_id = ?1", params![id.0])
                    .map_err(unreachable)?;
                removed += tx
                    .execute("DELETE FROM runs WHERE id = ?1", params![id.0])
                    .map_err(unreachable)?;
            }
            Ok(removed)
        })
    }

    fn tag(&mut self, ids: &[RunId], tag: &str) -> Result<usize, StoreError> {
        check_name(tag).map_err(|_| StoreError::InvalidTag(tag.to_string()))?;
        self.write_tx(|tx| {
            check_all(tx, ids)?;
            let mut added = 0;
            for id in ids {
                added += tx
                    .execute(
                        "INSERT OR IGNORE INTO tags (run_id, tag) VALUES (?1, ?2)",
                        params![id.0, tag],
                    )
                    .map_err(unreachable)?;
            }
            Ok(added)
        })
    }

    fn untag(&mut self, ids: &[RunId], tag: &str) -> Result<usize, StoreError> {
        self.write_tx(|tx| {
            let mut taken = 0;
            for id in ids {
                taken += tx
                    .execute(
                        "DELETE FROM tags WHERE run_id = ?1 AND tag = ?2",
                        params![id.0, tag],
                    )
                    .map_err(unreachable)?;
            }
            Ok(taken)
        })
    }
}

/// Refuses with `NotFound` the first id that names no run.
fn check_all(conn: &Connection, ids: &[RunId]) -> Result<(), StoreError> {
    for id in ids {
        let there: Option<i64> = conn
            .query_row("SELECT id FROM runs WHERE id = ?1", params![id.0], |row| {
                row.get(0)
            })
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
}
