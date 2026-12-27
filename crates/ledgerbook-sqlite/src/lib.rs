//! SQLite adapter of the store port. One file holds every run. Nothing is overwritten. [`locate_store`]
//! finds the store of a project in its workspace.

// Every public item is documented: a product that depends on ledgerbook reads this API in rustdoc.
#![warn(missing_docs)]

mod workspace;

pub use workspace::{locate_store, WorkspaceStore, FILE_NAME, PRODUCT};

use std::collections::BTreeSet;
use std::fmt::Display;
use std::path::Path;

use ledgerbook::domain::{Run, RunData, RunId};
use ledgerbook::error::StoreError;
use ledgerbook::store::{Filter, RunStore};
use ledgerbook_json as json;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value as Json;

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

/// A file that ledgerbook creates is readable by its owner only (ADR tgwx), on systems that have
/// such a mode. A file that already existed keeps its mode: it is not ledgerbook's to change.
#[cfg(unix)]
fn make_private(path: &Path) -> Result<(), StoreError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|error| StoreError::Unreachable(error.to_string()))
}

#[cfg(not(unix))]
fn make_private(_: &Path) -> Result<(), StoreError> {
    Ok(())
}

/// A store in one SQLite file.
pub struct SqliteStore {
    conn: Connection,
}

impl SqliteStore {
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

    /// Open an existing store without initialization, migration or permission changes.
    /// One read transaction pins all subsequent queries to the same snapshot.
    pub fn inspect(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| StoreError::Unreachable(format!("{}: {e}", path.display())))?;
        conn.execute_batch("BEGIN").map_err(unreachable)?;
        let found: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(unreachable)?;
        if found != SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchema {
                found,
                supported: SCHEMA_VERSION,
            });
        }
        conn.prepare(&format!("SELECT {COLUMNS} FROM runs LIMIT 0"))
            .map_err(corrupt)?;
        conn.prepare("SELECT run_id, tag FROM tags LIMIT 0")
            .map_err(corrupt)?;
        Ok(Self { conn })
    }

    /// Count a job without materializing its observations, tags or raw output.
    /// Like the ordinary summary, only an explicit false flag marks a failure.
    pub fn batch_counts(&self, id: &str) -> Result<(usize, usize), StoreError> {
        let (total,failed):(usize,usize)=self.conn.query_row(
            "SELECT count(*), coalesce(sum(EXISTS(SELECT 1 FROM json_each(runs.observations) o
            WHERE json_extract(o.value,'$.name')='completed' AND json_extract(o.value,'$.kind')='flag'
            AND json_type(o.value,'$.value')='false')),0) FROM runs WHERE json_extract(conditions,'$.batch')=?1",
            [id],|row|Ok((row.get(0)?,row.get(1)?))).map_err(corrupt)?;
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
            .map_err(unreachable)
    }

    /// Opens the file, creating it and its schema when it does not exist.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let is_new = !path.exists();
        let store = Self::with_connection(Connection::open(path).map_err(unreachable)?)?;
        if is_new {
            make_private(path)?;
        }
        Ok(store)
    }

    /// A store that lives in memory and is gone when it is dropped. For tests.
    pub fn in_memory() -> Result<Self, StoreError> {
        Self::with_connection(Connection::open_in_memory().map_err(unreachable)?)
    }

    fn with_connection(conn: Connection) -> Result<Self, StoreError> {
        let found: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(unreachable)?;
        if found > SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchema {
                found,
                supported: SCHEMA_VERSION,
            });
        }
        conn.pragma_update(None, "foreign_keys", true)
            .map_err(unreachable)?;
        let transaction = conn.unchecked_transaction().map_err(unreachable)?;
        transaction.execute_batch(SCHEMA).map_err(unreachable)?;
        transaction
            .prepare(&format!("SELECT {COLUMNS} FROM runs LIMIT 0"))
            .map_err(corrupt)?;
        transaction
            .pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(unreachable)?;
        transaction.commit().map_err(unreachable)?;
        Ok(Self { conn })
    }
}

impl SqliteStore {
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

impl RunStore for SqliteStore {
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

    fn delete(&mut self, ids: &[RunId]) -> Result<usize, StoreError> {
        let tx = self.conn.savepoint().map_err(unreachable)?;
        check_all(&tx, ids)?;
        let mut removed = 0;
        for id in ids {
            tx.execute("DELETE FROM tags WHERE run_id = ?1", params![id.0])
                .map_err(unreachable)?;
            removed += tx
                .execute("DELETE FROM runs WHERE id = ?1", params![id.0])
                .map_err(unreachable)?;
        }
        tx.commit().map_err(unreachable)?;
        Ok(removed)
    }

    fn tag(&mut self, ids: &[RunId], tag: &str) -> Result<usize, StoreError> {
        let tx = self.conn.savepoint().map_err(unreachable)?;
        check_all(&tx, ids)?;
        let mut added = 0;
        for id in ids {
            added += tx
                .execute(
                    "INSERT OR IGNORE INTO tags (run_id, tag) VALUES (?1, ?2)",
                    params![id.0, tag],
                )
                .map_err(unreachable)?;
        }
        tx.commit().map_err(unreachable)?;
        Ok(added)
    }

    fn untag(&mut self, ids: &[RunId], tag: &str) -> Result<usize, StoreError> {
        let tx = self.conn.savepoint().map_err(unreachable)?;
        let mut taken = 0;
        for id in ids {
            taken += tx
                .execute(
                    "DELETE FROM tags WHERE run_id = ?1 AND tag = ?2",
                    params![id.0, tag],
                )
                .map_err(unreachable)?;
        }
        tx.commit().map_err(unreachable)?;
        Ok(taken)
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

impl SqliteStore {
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
        let path =
            std::env::temp_dir().join(format!("ledgerbook-review-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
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
        std::fs::remove_file(path).unwrap();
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
        let path =
            std::env::temp_dir().join(format!("ledgerbook-snapshot-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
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
        drop(reader);
        drop(writer);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_file_keeps_its_runs_across_opens() {
        let path =
            std::env::temp_dir().join(format!("ledgerbook-sqlite-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let id = {
            let mut store = SqliteStore::open(&path).unwrap();
            store
                .insert(ledgerbook_testkit::number_run("m", Some("g"), 1.5))
                .unwrap()
        };
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.get(id).unwrap().data.group.as_deref(), Some("g"));
        drop(store);
        let _ = std::fs::remove_file(&path);
    }

    /// A store of schema version 1, written before tags (ADR yufv), opens, keeps its runs, and takes
    /// tags; its version becomes 2.
    #[test]
    fn a_failed_schema_upgrade_is_rolled_back() {
        let path =
            std::env::temp_dir().join(format!("ledgerbook-rollback-{}.db", std::process::id()));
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
        drop(conn);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn two_writers_cannot_claim_the_same_batch_even_before_recording() {
        let path =
            std::env::temp_dir().join(format!("ledgerbook-reserve-{}.db", std::process::id()));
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
        drop(reopened);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_store_of_version_1_is_upgraded_and_keeps_its_runs() {
        let path =
            std::env::temp_dir().join(format!("ledgerbook-upgrade-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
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
        drop(store);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_newer_schema_is_refused_not_changed() {
        let path =
            std::env::temp_dir().join(format!("ledgerbook-schema-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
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
        let _ = std::fs::remove_file(&path);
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
        let path =
            std::env::temp_dir().join(format!("ledgerbook-mode-new-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        drop(SqliteStore::open(&path).unwrap());
        assert_eq!(mode(&path), 0o600);
        let _ = std::fs::remove_file(&path);
    }

    /// A file that was there before is not ledgerbook's to change.
    #[cfg(unix)]
    #[test]
    fn an_existing_store_file_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let path =
            std::env::temp_dir().join(format!("ledgerbook-mode-old-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        drop(SqliteStore::open(&path).unwrap());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        drop(SqliteStore::open(&path).unwrap());
        assert_eq!(mode(&path), 0o644);
        let _ = std::fs::remove_file(&path);
    }
}
