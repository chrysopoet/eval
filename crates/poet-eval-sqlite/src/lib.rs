//! SQLite adapter of the store port. One file holds every run. Nothing is overwritten. [`locate_store`]
//! finds the store of a project in its workspace.

// Every public item is documented: a product that depends on poet-eval reads this API in rustdoc.
#![warn(missing_docs)]

mod read;
mod schema;
mod workspace;
mod write;

#[cfg(test)]
mod tests;

pub use read::BatchSummary;
pub use schema::SCHEMA_VERSION;
pub use workspace::{locate_existing_store, locate_store, WorkspaceStore, FILE_NAME, PRODUCT};

use std::fmt::Display;
use std::marker::PhantomData;
use std::path::Path;
use std::time::Duration;

use poet_eval::error::StoreError;
use rusqlite::{Connection, ErrorCode, TransactionBehavior};

/// Wait up to five seconds when another reader or writer holds a SQLite lock.
pub(crate) const BUSY_TIMEOUT: Duration = Duration::from_millis(5_000);

/// Create a new store file atomically with mode `0o600` on Unix before SQLite opens it.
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
/// use poet_eval::store::RunStore;
/// use poet_eval_sqlite::SqliteStore;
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
    pub(crate) conn: Connection,
    _mode: PhantomData<M>,
}

impl SqliteStore<ReadWrite> {
    /// Opens the file, creating it and initializing schema v3 when it does not exist.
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
        if found != SCHEMA_VERSION && found != 0 {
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
        if found == SCHEMA_VERSION && schema::has_required_schema(&conn)? {
            return Ok(Self {
                conn,
                _mode: PhantomData,
            });
        }
        let transaction = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(unreachable)?;
        let current: i64 = transaction
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(classify_sqlite_error)?;
        if current == SCHEMA_VERSION && schema::has_required_schema(&transaction)? {
            transaction.commit().map_err(unreachable)?;
            return Ok(Self {
                conn,
                _mode: PhantomData,
            });
        }
        if current != 0 && current != SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchema {
                found: current,
                supported: SCHEMA_VERSION,
            });
        }
        transaction
            .execute_batch(schema::SCHEMA_V3)
            .map_err(unreachable)?;
        if !schema::has_required_schema(&transaction)? {
            return Err(StoreError::CorruptData(
                "store schema v3 verification failed after initialization".into(),
            ));
        }
        transaction
            .pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(unreachable)?;
        transaction.commit().map_err(unreachable)?;
        Ok(Self {
            conn,
            _mode: PhantomData,
        })
    }
}

impl SqliteStore<ReadOnly> {
    /// Open an existing store without initialization or permission changes.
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
        if !schema::has_required_schema(&conn)? {
            return Err(StoreError::CorruptData(
                "store schema v3 is incomplete or damaged".into(),
            ));
        }
        Ok(Self {
            conn,
            _mode: PhantomData,
        })
    }
}

pub(crate) fn corrupt(error: impl Display) -> StoreError {
    StoreError::CorruptData(error.to_string())
}

pub(crate) fn unreachable(error: rusqlite::Error) -> StoreError {
    StoreError::Unreachable(error.to_string())
}

pub(crate) fn is_transient_or_io(error: &rusqlite::Error) -> bool {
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

pub(crate) fn classify_sqlite_error(error: rusqlite::Error) -> StoreError {
    if is_transient_or_io(&error) {
        unreachable(error)
    } else {
        corrupt(error)
    }
}
