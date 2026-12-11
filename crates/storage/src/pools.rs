//! Opening the read / write connection pools behind [`crate::SqliteSessionStore`].
//!
//! Layout (#194):
//! - **WAL** (the normal case): a single-connection `write_pool` that every `INSERT` /
//!   `UPDATE` / `DELETE` and write transaction goes through, so in-process writes are
//!   serialized by the pool itself, plus a multi-connection, `read_only` `read_pool` for
//!   `SELECT`s. A write accidentally sent to `read_pool` fails fast (`SQLITE_READONLY`)
//!   instead of racing the writer.
//! - **Rollback journal fallback**: on filesystems without WAL shared-memory support
//!   (some NFS / SMB / FUSE / container mounts) `journal_mode = WAL` fails or silently
//!   stays `delete`. Two connections would then lock each other (`SHARED` vs
//!   `EXCLUSIVE`), so both fields share one single-connection pool in `DELETE` mode.
//! - **In-memory**: every in-memory connection is its own database, so both fields share
//!   one single-connection pool that never expires.

use std::time::Duration;

use oort_agent::StoreError;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{ConnectOptions, SqlitePool};

use crate::backend;

/// Readers allowed at once in WAL mode.
const READ_CONNECTIONS: u32 = 4;
/// How long a caller may queue for the single writer (or the shared fallback connection)
/// before failing. Generous: writes used to wait on an unbounded in-process mutex.
const WRITE_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(300);
const BUSY_TIMEOUT: Duration = Duration::from_secs(15);
/// Statements at least this slow are logged at `WARN` (`sqlx::query` target), on every
/// connection, so no call site has to time itself.
const SLOW_STATEMENT: Duration = Duration::from_millis(200);

/// The pools a store runs on; `read` and `write` are the same pool outside WAL mode.
pub(crate) struct Pools {
    pub(crate) write: SqlitePool,
    pub(crate) read: SqlitePool,
}

impl Pools {
    /// One pool for both reads and writes.
    pub(crate) fn shared(pool: SqlitePool) -> Self {
        Self {
            read: pool.clone(),
            write: pool,
        }
    }

    /// Opens a file database: WAL read/write pools, or the single-connection rollback
    /// journal pool when WAL is unavailable.
    pub(crate) async fn open_file(opts: SqliteConnectOptions) -> Result<Self, StoreError> {
        let wal_err = match open_wal(opts.clone()).await {
            Ok(Ok(pools)) => return Ok(pools),
            Ok(Err(mode)) => format!("journal_mode stayed `{mode}`"),
            Err(e) => e.to_string(),
        };
        tracing::warn!(
            database = %opts.get_filename().display(),
            reason = %wal_err,
            "SQLite WAL mode unavailable; falling back to a single connection in DELETE \
             journal mode (reads and writes are serialized)"
        );
        match open_rollback(opts).await {
            Ok(pool) => Ok(Self::shared(pool)),
            Err(e) => Err(backend(format!(
                "open sqlite database: WAL: {wal_err}; DELETE fallback: {e}"
            ))),
        }
    }

    /// A private in-memory database pinned to one connection that never expires.
    pub(crate) async fn open_memory(opts: SqliteConnectOptions) -> Result<Self, StoreError> {
        let pool = single_connection()
            .connect_with(base_pragmas(opts).journal_mode(SqliteJournalMode::Wal))
            .await
            .map_err(backend)?;
        Ok(Self::shared(pool))
    }
}

/// `Ok(Err(mode))` when the connection opened but SQLite kept a non-WAL journal mode.
async fn open_wal(opts: SqliteConnectOptions) -> Result<Result<Pools, String>, sqlx::Error> {
    let write = single_connection()
        .connect_with(
            base_pragmas(opts.clone())
                .journal_mode(SqliteJournalMode::Wal)
                .synchronous(SqliteSynchronous::Normal),
        )
        .await?;
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&write)
        .await?;
    if !mode.eq_ignore_ascii_case("wal") {
        write.close().await;
        return Ok(Err(mode));
    }
    // The journal mode is persistent in the file, and a read-only connection may not set
    // it, so readers inherit WAL from the writer instead of requesting it.
    let read = SqlitePoolOptions::new()
        .max_connections(READ_CONNECTIONS)
        .connect_with(base_pragmas(opts).create_if_missing(false).read_only(true))
        .await;
    match read {
        Ok(read) => Ok(Ok(Pools { write, read })),
        Err(e) => {
            write.close().await;
            Err(e)
        }
    }
}

async fn open_rollback(opts: SqliteConnectOptions) -> Result<SqlitePool, sqlx::Error> {
    single_connection()
        .connect_with(
            base_pragmas(opts)
                .journal_mode(SqliteJournalMode::Delete)
                // Safer than NORMAL against power loss in rollback-journal mode.
                .synchronous(SqliteSynchronous::Full),
        )
        .await
}

/// A pool of exactly one long-lived connection. Keeping the writer open for the store's
/// lifetime also keeps the WAL `-shm` / `-wal` files around for the read-only readers.
fn single_connection() -> SqlitePoolOptions {
    SqlitePoolOptions::new()
        .max_connections(1)
        .min_connections(1)
        .acquire_timeout(WRITE_ACQUIRE_TIMEOUT)
        .idle_timeout(None)
        .max_lifetime(None)
}

fn base_pragmas(opts: SqliteConnectOptions) -> SqliteConnectOptions {
    opts.foreign_keys(true)
        .busy_timeout(BUSY_TIMEOUT)
        .log_slow_statements(log::LevelFilter::Warn, SLOW_STATEMENT)
}

/// Opens `opts` straight into the rollback-journal fallback, as if WAL were unavailable.
#[cfg(test)]
pub(crate) async fn open_rollback_for_test(opts: SqliteConnectOptions) -> Pools {
    Pools::shared(open_rollback(opts).await.expect("open rollback pool"))
}
