//! SQLite adapter of the store port. One file holds every run. Nothing is overwritten.

use std::fmt::Display;
use std::path::Path;

use ledgerbook::domain::{Run, RunData, RunId};
use ledgerbook::error::StoreError;
use ledgerbook::store::{Filter, RunStore};
use ledgerbook_json as json;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value as Json;

/// The schema this build reads and writes. A newer file is refused, never changed.
const SCHEMA_VERSION: i64 = 1;

const SCHEMA: &str = "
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
";

const COLUMNS: &str = "id, measurement, grp, recorded_at_ms, conditions, observations, raw";

pub struct SqliteStore {
    conn: Connection,
}

impl SqliteStore {
    /// Opens the file, creating it and its schema when it does not exist.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        Self::with_connection(Connection::open(path).map_err(unreachable)?)
    }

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
        conn.execute_batch(SCHEMA).map_err(unreachable)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(unreachable)?;
        Ok(Self { conn })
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
) -> Result<Run, StoreError> {
    let conditions = json::conditions_from_json(&parse(&conditions)?).map_err(corrupt)?;
    let observations = json::observations_from_json(&parse(&observations)?).map_err(corrupt)?;
    Ok(Run {
        id: RunId(id),
        data: RunData {
            measurement,
            group,
            recorded_at_ms,
            conditions,
            observations,
            raw,
        },
    })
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
            Some(row) => to_run(row),
            None => Err(StoreError::NotFound(id)),
        }
    }

    fn list(&self, filter: &Filter) -> Result<Vec<Run>, StoreError> {
        let mut statement = self
            .conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM runs
                 WHERE (?1 IS NULL OR measurement = ?1) AND (?2 IS NULL OR grp = ?2)
                 ORDER BY id"
            ))
            .map_err(unreachable)?;
        let rows = statement
            .query_map(params![filter.measurement, filter.group], read_row)
            .map_err(unreachable)?;
        let mut runs = Vec::new();
        for row in rows {
            let run = to_run(row.map_err(unreachable)?)?;
            if filter.matches(&run) {
                runs.push(run);
            }
        }
        Ok(runs)
    }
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
                supported: 1
            })
        ));
        let _ = std::fs::remove_file(&path);
    }
}
