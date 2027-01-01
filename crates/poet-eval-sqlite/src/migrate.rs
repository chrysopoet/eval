//! Backup snapshots, migration preview, and transactional v1/v2 -> v3 schema migration.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use poet_eval::domain::{Value, COMPLETED};
use poet_eval::error::StoreError;
use poet_eval::workflow::BATCH;
use poet_eval_json as json;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::Value as Json;

use crate::schema::{
    has_required_schema, intern_condition_set, table_exists, upsert_batch_row, SCHEMA_V3,
    SCHEMA_VERSION, V3_INDEXES,
};
use crate::{classify_sqlite_error, corrupt, unreachable, BUSY_TIMEOUT};

/// Read-only preview of what `migrate` would do on an existing store file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationPreview {
    /// Path of the store inspected.
    pub store: PathBuf,
    /// Current `PRAGMA user_version` in the file.
    pub from_version: i64,
    /// Target schema version (`3`).
    pub to_version: i64,
    /// Whether the file needs migration.
    pub needs_migration: bool,
    /// Number of runs currently stored.
    pub runs: usize,
    /// Number of tag rows currently stored.
    pub tags: usize,
    /// Number of runs carrying a non-null `raw` payload.
    pub raw_rows: usize,
    /// Default pre-migration backup snapshot path when migration is needed.
    pub default_backup: Option<PathBuf>,
}

/// Summary of a completed `migrate` operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    /// Path of the migrated store.
    pub store: PathBuf,
    /// Schema version before migration.
    pub from_version: i64,
    /// Schema version after migration.
    pub to_version: i64,
    /// Whether a migration actually ran (`false` if already up to date).
    pub migrated: bool,
    /// Path to the `0o600` pre-migration backup snapshot, if created.
    pub backup: Option<PathBuf>,
    /// Runs present after migration.
    pub runs: usize,
    /// Tags present after migration.
    pub tags: usize,
    /// Interned distinct condition sets present after migration.
    pub condition_sets: usize,
    /// Batch summary rows present after migration.
    pub batches: usize,
    /// Sparse `run_raw` rows present after migration.
    pub raw_rows: usize,
}

/// Transactional built-in upgrade from schema v1 or v2 to schema v3 inside an active `BEGIN IMMEDIATE`.
///
/// Preserves exact `runs.id` values and `sqlite_sequence`, verifies run/tag/batch parity before
/// swapping tables, and bumps `PRAGMA user_version = 3`. Any error rolls back the entire transaction.
pub(crate) fn upgrade_legacy_to_v3(tx: &Transaction<'_>) -> Result<(), StoreError> {
    // Validate legacy runs table structure before touching anything.
    tx.prepare(
        "SELECT id, measurement, grp, recorded_at_ms, conditions, observations, raw FROM runs LIMIT 0",
    )
    .map_err(classify_sqlite_error)?;

    let has_legacy_tags = table_exists(tx, "tags")?;
    let has_legacy_reserved = table_exists(tx, "reserved_batches")?;
    let has_sqlite_sequence = table_exists(tx, "sqlite_sequence")?;

    let src_runs: i64 = tx
        .query_row("SELECT count(*) FROM runs", [], |row| row.get(0))
        .map_err(classify_sqlite_error)?;
    let src_tags: i64 = if has_legacy_tags {
        tx.query_row("SELECT count(*) FROM tags", [], |row| row.get(0))
            .map_err(classify_sqlite_error)?
    } else {
        0
    };
    let old_seq: i64 = if has_sqlite_sequence {
        tx.query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'runs'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(classify_sqlite_error)?
        .unwrap_or(0)
    } else {
        0
    };

    // Create staging v3 tables alongside legacy tables.
    tx.execute_batch(
        "
        CREATE TABLE condition_sets (
            id   INTEGER PRIMARY KEY,
            json TEXT UNIQUE NOT NULL
        );
        CREATE TABLE condition_entries (
            key              TEXT NOT NULL,
            value            TEXT NOT NULL,
            condition_set_id INTEGER NOT NULL REFERENCES condition_sets (id) ON DELETE CASCADE,
            PRIMARY KEY (key, value, condition_set_id)
        ) WITHOUT ROWID;
        CREATE TABLE runs_v3 (
            id               INTEGER PRIMARY KEY AUTOINCREMENT,
            measurement      TEXT NOT NULL,
            grp              TEXT,
            batch_id         TEXT,
            recorded_at_ms   INTEGER NOT NULL,
            failed           INTEGER NOT NULL,
            condition_set_id INTEGER NOT NULL REFERENCES condition_sets (id),
            observations     TEXT NOT NULL
        );
        CREATE TABLE run_raw (
            run_id INTEGER PRIMARY KEY REFERENCES runs_v3 (id) ON DELETE CASCADE,
            raw    TEXT NOT NULL
        );
        CREATE TABLE tags_v3 (
            run_id INTEGER NOT NULL REFERENCES runs_v3 (id) ON DELETE CASCADE,
            tag    TEXT NOT NULL,
            PRIMARY KEY (run_id, tag)
        ) WITHOUT ROWID;
        CREATE TABLE reserved_batches_v3 (
            id TEXT PRIMARY KEY NOT NULL
        ) WITHOUT ROWID;
        CREATE TABLE batches (
            batch_id     TEXT NOT NULL,
            measurement  TEXT NOT NULL,
            first_ms     INTEGER NOT NULL,
            last_ms      INTEGER NOT NULL,
            last_run_id  INTEGER NOT NULL,
            run_count    INTEGER NOT NULL,
            failed_count INTEGER NOT NULL,
            PRIMARY KEY (batch_id, measurement)
        ) WITHOUT ROWID;
        ",
    )
    .map_err(unreachable)?;

    let mut expected_batches: BTreeMap<(String, String), (i64, i64)> = BTreeMap::new();
    let mut max_run_id: i64 = 0;

    {
        let mut src = tx
            .prepare(
                "SELECT id, measurement, grp, recorded_at_ms, conditions, observations, raw
                 FROM runs
                 ORDER BY id ASC",
            )
            .map_err(classify_sqlite_error)?;
        let mut insert_run = tx
            .prepare(
                "INSERT INTO runs_v3
                     (id, measurement, grp, batch_id, recorded_at_ms, failed, condition_set_id, observations)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )
            .map_err(unreachable)?;
        let mut insert_raw = tx
            .prepare("INSERT INTO run_raw (run_id, raw) VALUES (?1, ?2)")
            .map_err(unreachable)?;
        let mut rows = src.query([]).map_err(classify_sqlite_error)?;
        while let Some(row) = rows.next().map_err(classify_sqlite_error)? {
            let id: i64 = row.get(0).map_err(classify_sqlite_error)?;
            let measurement: String = row.get(1).map_err(classify_sqlite_error)?;
            let group: Option<String> = row.get(2).map_err(classify_sqlite_error)?;
            let recorded_at_ms: i64 = row.get(3).map_err(classify_sqlite_error)?;
            let conditions_text: String = row.get(4).map_err(classify_sqlite_error)?;
            let observations_text: String = row.get(5).map_err(classify_sqlite_error)?;
            let raw: Option<String> = row.get(6).map_err(classify_sqlite_error)?;

            let cond_json: Json = serde_json::from_str(&conditions_text).map_err(corrupt)?;
            let conditions = json::conditions_from_json(&cond_json).map_err(corrupt)?;
            let obs_json: Json = serde_json::from_str(&observations_text).map_err(corrupt)?;
            let observations = json::observations_from_json(&obs_json).map_err(corrupt)?;

            let batch_id = conditions.get(BATCH).cloned();
            let failed = i64::from(
                observations
                    .iter()
                    .any(|o| o.name == COMPLETED && o.value == Value::Flag(false)),
            );
            let set_id = intern_condition_set(tx, &conditions)?;

            insert_run
                .execute(params![
                    id,
                    &measurement,
                    &group,
                    &batch_id,
                    recorded_at_ms,
                    failed,
                    set_id,
                    &observations_text,
                ])
                .map_err(unreachable)?;
            if let Some(raw_text) = raw {
                insert_raw
                    .execute(params![id, raw_text])
                    .map_err(unreachable)?;
            }
            if let Some(batch) = &batch_id {
                upsert_batch_row(tx, batch, &measurement, recorded_at_ms, id, failed)?;
                let entry = expected_batches
                    .entry((batch.clone(), measurement.clone()))
                    .or_insert((0, 0));
                entry.0 += 1;
                entry.1 += failed;
            }
            if id > max_run_id {
                max_run_id = id;
            }
        }
    }

    if has_legacy_tags {
        tx.execute(
            "INSERT INTO tags_v3 (run_id, tag) SELECT run_id, tag FROM tags",
            [],
        )
        .map_err(classify_sqlite_error)?;
    }
    if has_legacy_reserved {
        tx.execute(
            "INSERT INTO reserved_batches_v3 (id) SELECT id FROM reserved_batches",
            [],
        )
        .map_err(classify_sqlite_error)?;
    }

    // Verify run, tag, and per-batch parity before swapping tables.
    let dst_runs: i64 = tx
        .query_row("SELECT count(*) FROM runs_v3", [], |row| row.get(0))
        .map_err(classify_sqlite_error)?;
    let dst_tags: i64 = tx
        .query_row("SELECT count(*) FROM tags_v3", [], |row| row.get(0))
        .map_err(classify_sqlite_error)?;
    if dst_runs != src_runs || dst_tags != src_tags {
        return Err(StoreError::CorruptData(format!(
            "v3 migration parity mismatch: runs {dst_runs} != {src_runs} or tags {dst_tags} != {src_tags}"
        )));
    }
    {
        let mut actual_batches: BTreeMap<(String, String), (i64, i64)> = BTreeMap::new();
        let mut stmt = tx
            .prepare("SELECT batch_id, measurement, run_count, failed_count FROM batches")
            .map_err(classify_sqlite_error)?;
        let mut rows = stmt.query([]).map_err(classify_sqlite_error)?;
        while let Some(row) = rows.next().map_err(classify_sqlite_error)? {
            let batch_id: String = row.get(0).map_err(unreachable)?;
            let measurement: String = row.get(1).map_err(unreachable)?;
            let run_count: i64 = row.get(2).map_err(unreachable)?;
            let failed_count: i64 = row.get(3).map_err(unreachable)?;
            actual_batches.insert((batch_id, measurement), (run_count, failed_count));
        }
        if actual_batches != expected_batches {
            return Err(StoreError::CorruptData(
                "v3 migration parity mismatch in derived batches table".into(),
            ));
        }
    }

    // Swap tables cleanly (drop legacy tables, rename v3 staging tables).
    // SQLite updates foreign-key references in `run_raw` and `tags_v3` automatically on ALTER TABLE RENAME.
    if has_legacy_tags {
        tx.execute("DROP TABLE tags", []).map_err(unreachable)?;
    }
    if has_legacy_reserved {
        tx.execute("DROP TABLE reserved_batches", [])
            .map_err(unreachable)?;
    }
    tx.execute("DROP TABLE runs", []).map_err(unreachable)?;
    tx.execute("ALTER TABLE runs_v3 RENAME TO runs", [])
        .map_err(unreachable)?;
    tx.execute("ALTER TABLE tags_v3 RENAME TO tags", [])
        .map_err(unreachable)?;
    tx.execute(
        "ALTER TABLE reserved_batches_v3 RENAME TO reserved_batches",
        [],
    )
    .map_err(unreachable)?;

    // Recreate all v3 indexes.
    tx.execute_batch(V3_INDEXES).map_err(unreachable)?;

    // Preserve exact sqlite_sequence so deleted IDs are never reused after migration.
    let preserved_seq = old_seq.max(max_run_id);
    if preserved_seq > 0 {
        tx.execute("DELETE FROM sqlite_sequence WHERE name = 'runs'", [])
            .map_err(unreachable)?;
        tx.execute(
            "INSERT INTO sqlite_sequence (name, seq) VALUES ('runs', ?1)",
            [preserved_seq],
        )
        .map_err(unreachable)?;
    }

    tx.pragma_update(None, "user_version", SCHEMA_VERSION)
        .map_err(unreachable)?;
    Ok(())
}

/// Default backup path next to `store_path` for a pre-migration snapshot.
pub(crate) fn default_backup_path(store_path: &Path, from_version: i64) -> PathBuf {
    let mut name = store_path
        .file_name()
        .map(|s| s.to_os_string())
        .unwrap_or_else(|| "poet-eval.db".into());
    name.push(format!(".v{from_version}.bak"));
    store_path.with_file_name(name)
}

/// Read-only inspection of a store file's migration status.
pub(crate) fn inspect_migration(path: &Path) -> Result<MigrationPreview, StoreError> {
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| StoreError::Unreachable(format!("{}: {e}", path.display())))?;
    conn.busy_timeout(BUSY_TIMEOUT).map_err(unreachable)?;
    conn.pragma_update(None, "query_only", true)
        .map_err(unreachable)?;
    conn.execute_batch("BEGIN DEFERRED").map_err(unreachable)?;
    let from_version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(classify_sqlite_error)?;
    if from_version < 0 {
        return Err(StoreError::CorruptData(format!(
            "invalid schema version {from_version}"
        )));
    }
    if from_version > SCHEMA_VERSION {
        return Err(StoreError::UnsupportedSchema {
            found: from_version,
            supported: SCHEMA_VERSION,
        });
    }
    if from_version == 0 {
        return Err(StoreError::UnsupportedSchema {
            found: 0,
            supported: SCHEMA_VERSION,
        });
    }
    let needs_migration = from_version < SCHEMA_VERSION || !has_required_schema(&conn)?;
    let runs: usize = conn
        .query_row("SELECT count(*) FROM runs", [], |row| row.get(0))
        .map_err(classify_sqlite_error)?;
    let tags: usize = if table_exists(&conn, "tags")? {
        conn.query_row("SELECT count(*) FROM tags", [], |row| row.get(0))
            .map_err(classify_sqlite_error)?
    } else {
        0
    };
    let raw_rows: usize = if from_version == SCHEMA_VERSION && table_exists(&conn, "run_raw")? {
        conn.query_row("SELECT count(*) FROM run_raw", [], |row| row.get(0))
            .map_err(classify_sqlite_error)?
    } else {
        conn.query_row(
            "SELECT count(*) FROM runs WHERE raw IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .map_err(classify_sqlite_error)?
    };
    let default_backup = needs_migration.then(|| default_backup_path(path, from_version));
    Ok(MigrationPreview {
        store: path.to_path_buf(),
        from_version,
        to_version: SCHEMA_VERSION,
        needs_migration,
        runs,
        tags,
        raw_rows,
        default_backup,
    })
}

struct TempBackupDir(PathBuf);

impl TempBackupDir {
    fn create_in(parent: &Path) -> Result<Self, StoreError> {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};

        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);

        for _ in 0..64 {
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(".poet-eval-backup-{pid}-{nanos}-{seq}"));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&candidate) {
                Ok(()) => return Ok(Self(candidate)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(StoreError::Unreachable(format!(
                        "{}: {e}",
                        parent.display()
                    )));
                }
            }
        }
        Err(StoreError::Unreachable(format!(
            "{}: could not create a unique backup staging directory",
            parent.display()
        )))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempBackupDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Create a transactionally consistent `0o600` SQLite backup snapshot using `VACUUM INTO` inside a
/// private `0o700` temp directory before atomically moving it to `dst_path`.
fn create_backup_snapshot(conn: &Connection, dst_path: &Path) -> Result<(), StoreError> {
    if dst_path.exists() {
        return Err(StoreError::Unreachable(format!(
            "backup path {} already exists; choose a fresh --backup path or remove the old backup",
            dst_path.display()
        )));
    }
    let parent = dst_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let temp_dir = TempBackupDir::create_in(parent)?;
    let staged = temp_dir.path().join("snapshot.db");
    let staged_str = staged.to_str().ok_or_else(|| {
        StoreError::Unreachable(format!(
            "backup path {} is not valid UTF-8",
            staged.display()
        ))
    })?;
    conn.execute("VACUUM INTO ?1", [staged_str])
        .map_err(unreachable)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o600))
            .map_err(|e| StoreError::Unreachable(format!("{}: {e}", staged.display())))?;
    }
    fs::hard_link(&staged, dst_path)
        .map_err(|e| StoreError::Unreachable(format!("{}: {e}", dst_path.display())))?;
    Ok(())
}

/// Explicitly migrate a store file to schema v3 with a `0o600` pre-migration backup snapshot.
pub(crate) fn migrate_file(
    path: &Path,
    backup_override: Option<&Path>,
) -> Result<MigrationReport, StoreError> {
    let preview = inspect_migration(path)?;
    if !preview.needs_migration {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| StoreError::Unreachable(format!("{}: {e}", path.display())))?;
        let condition_sets: usize = conn
            .query_row("SELECT count(*) FROM condition_sets", [], |r| r.get(0))
            .map_err(classify_sqlite_error)?;
        let batches: usize = conn
            .query_row("SELECT count(*) FROM batches", [], |r| r.get(0))
            .map_err(classify_sqlite_error)?;
        return Ok(MigrationReport {
            store: path.to_path_buf(),
            from_version: preview.from_version,
            to_version: SCHEMA_VERSION,
            migrated: false,
            backup: None,
            runs: preview.runs,
            tags: preview.tags,
            condition_sets,
            batches,
            raw_rows: preview.raw_rows,
        });
    }

    let backup_path = backup_override
        .map(Path::to_path_buf)
        .unwrap_or_else(|| default_backup_path(path, preview.from_version));

    let mut conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e| StoreError::Unreachable(format!("{}: {e}", path.display())))?;
    conn.busy_timeout(BUSY_TIMEOUT).map_err(unreachable)?;
    conn.pragma_update(None, "foreign_keys", true)
        .map_err(unreachable)?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(unreachable)?;
    conn.pragma_update(None, "synchronous", "NORMAL")
        .map_err(unreachable)?;

    // Capture a consistent 0o600 pre-migration backup before modifying the database.
    create_backup_snapshot(&conn, &backup_path)?;

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(unreachable)?;
    let current: i64 = tx
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(classify_sqlite_error)?;
    if current == 1 || current == 2 {
        upgrade_legacy_to_v3(&tx)?;
    } else if current == SCHEMA_VERSION {
        tx.execute_batch(SCHEMA_V3).map_err(unreachable)?;
    } else {
        return Err(StoreError::UnsupportedSchema {
            found: current,
            supported: SCHEMA_VERSION,
        });
    }
    tx.commit().map_err(unreachable)?;

    // Reclaim legacy v2 inline column space after the atomic migration commit.
    conn.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")
        .map_err(unreachable)?;

    let runs: usize = conn
        .query_row("SELECT count(*) FROM runs", [], |r| r.get(0))
        .map_err(classify_sqlite_error)?;
    let tags: usize = conn
        .query_row("SELECT count(*) FROM tags", [], |r| r.get(0))
        .map_err(classify_sqlite_error)?;
    let condition_sets: usize = conn
        .query_row("SELECT count(*) FROM condition_sets", [], |r| r.get(0))
        .map_err(classify_sqlite_error)?;
    let batches: usize = conn
        .query_row("SELECT count(*) FROM batches", [], |r| r.get(0))
        .map_err(classify_sqlite_error)?;
    let raw_rows: usize = conn
        .query_row("SELECT count(*) FROM run_raw", [], |r| r.get(0))
        .map_err(classify_sqlite_error)?;

    Ok(MigrationReport {
        store: path.to_path_buf(),
        from_version: preview.from_version,
        to_version: SCHEMA_VERSION,
        migrated: true,
        backup: Some(backup_path),
        runs,
        tags,
        condition_sets,
        batches,
        raw_rows,
    })
}
