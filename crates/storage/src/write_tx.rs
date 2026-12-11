//! Serialized SQLite write transactions with `BEGIN IMMEDIATE`, `SQLITE_BUSY` retry,
//! and lock/duration observability.
//!
//! Why this exists:
//! In SQLite WAL mode with a connection pool (`max_connections > 1`), `sqlx::Pool::begin()`
//! issues `BEGIN DEFERRED`. When two connections both start a deferred transaction, execute
//! a `SELECT`, and then attempt to upgrade to a write lock, SQLite immediately returns
//! `SQLITE_BUSY` (code 5) *without* waiting for `busy_timeout` to avoid deadlock.
//!
//! Every write runs on the single-connection `write_pool` (#194), which serializes writes
//! in-process without a separate mutex. Opening write transactions with `BEGIN IMMEDIATE`
//! and retrying transient `SQLITE_BUSY` / `SQLITE_LOCKED` errors (e.g. from another
//! process) prevents upgrade deadlocks and surfaces slow-lock diagnostics in tracing logs.

use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant};

use oort_agent::StoreError;
use sqlx::{Sqlite, SqliteConnection, Transaction};

use crate::{SqliteSessionStore, backend};

const BUSY_RETRY_DELAYS_MS: &[u64] = &[25, 75, 175, 375];
const SLOW_LOCK_WAIT_MS: u128 = 200;
const SLOW_TX_MS: u128 = 200;

/// SQLite write transaction (`BEGIN IMMEDIATE`) holding the store's single writer connection.
pub(crate) struct WriteTx<'a> {
    tx: Option<Transaction<'a, Sqlite>>,
    op: &'static str,
    tx_started: Instant,
    lock_wait_ms: u128,
    retries: u32,
}

impl Deref for WriteTx<'_> {
    type Target = SqliteConnection;

    fn deref(&self) -> &Self::Target {
        self.tx.as_deref().expect("WriteTx still active")
    }
}

impl DerefMut for WriteTx<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.tx.as_deref_mut().expect("WriteTx still active")
    }
}

impl WriteTx<'_> {
    /// Commits the transaction and logs duration / lock-wait / retry metrics when notable.
    pub(crate) async fn commit(mut self) -> Result<(), StoreError> {
        let tx = self.tx.take().expect("WriteTx still active");
        let res = tx.commit().await.map_err(backend);
        let tx_ms = self.tx_started.elapsed().as_millis();
        match &res {
            Err(err) => {
                tracing::warn!(
                    op = self.op,
                    tx_ms,
                    lock_wait_ms = self.lock_wait_ms,
                    retries = self.retries,
                    error = %err,
                    "sqlite write transaction commit failed"
                );
            }
            Ok(()) if tx_ms >= SLOW_TX_MS || self.retries > 0 => {
                tracing::warn!(
                    op = self.op,
                    tx_ms,
                    lock_wait_ms = self.lock_wait_ms,
                    retries = self.retries,
                    "slow or retried sqlite write transaction"
                );
            }
            Ok(()) => {
                tracing::debug!(
                    op = self.op,
                    tx_ms,
                    lock_wait_ms = self.lock_wait_ms,
                    "sqlite write transaction committed"
                );
            }
        }
        res
    }
}

impl Drop for WriteTx<'_> {
    fn drop(&mut self) {
        if self.tx.is_some() {
            let tx_ms = self.tx_started.elapsed().as_millis();
            if tx_ms >= SLOW_TX_MS {
                tracing::warn!(
                    op = self.op,
                    tx_ms,
                    lock_wait_ms = self.lock_wait_ms,
                    retries = self.retries,
                    "sqlite write transaction rolled back after slow hold"
                );
            } else {
                tracing::debug!(
                    op = self.op,
                    tx_ms,
                    lock_wait_ms = self.lock_wait_ms,
                    "sqlite write transaction rolled back"
                );
            }
        }
    }
}

pub(crate) fn is_sqlite_busy_or_locked(err: &sqlx::Error) -> bool {
    let sqlx::Error::Database(db) = err else {
        return false;
    };
    if let Some(code) = db.code()
        && let Ok(num) = code.parse::<u32>()
    {
        // Primary SQLite error codes are the low 8 bits:
        // SQLITE_BUSY = 5, SQLITE_LOCKED = 6 (covers extended codes like 261, 517, 262, ...).
        let primary = num & 0xff;
        if primary == 5 || primary == 6 {
            return true;
        }
    }
    let msg = db.message();
    msg.contains("database is locked") || msg.contains("database table is locked")
}

pub(crate) fn is_store_error_busy(err: &StoreError) -> bool {
    let StoreError::Backend(msg) = err else {
        return false;
    };
    msg.contains("(code: 5)")
        || msg.contains("(code: 6)")
        || msg.contains("database is locked")
        || msg.contains("database table is locked")
}

impl SqliteSessionStore {
    /// Begins a serialized `BEGIN IMMEDIATE` write transaction with `SQLITE_BUSY` retry and
    /// slow-lock / duration logging.
    pub(crate) async fn begin_write(&self, op: &'static str) -> Result<WriteTx<'_>, StoreError> {
        let wait_started = Instant::now();
        let mut attempt = 0usize;
        loop {
            // Waiting for the single writer connection is the in-process write lock.
            match self.write_pool.begin_with("BEGIN IMMEDIATE").await {
                Ok(tx) => {
                    let lock_wait_ms = wait_started.elapsed().as_millis();
                    if lock_wait_ms >= SLOW_LOCK_WAIT_MS || attempt > 0 {
                        tracing::warn!(
                            op,
                            lock_wait_ms,
                            retries = attempt,
                            "sqlite write lock acquired after wait/retry"
                        );
                    }
                    return Ok(WriteTx {
                        tx: Some(tx),
                        op,
                        tx_started: Instant::now(),
                        lock_wait_ms,
                        retries: attempt as u32,
                    });
                }
                Err(e) if is_sqlite_busy_or_locked(&e) && attempt < BUSY_RETRY_DELAYS_MS.len() => {
                    let delay_ms = BUSY_RETRY_DELAYS_MS[attempt];
                    attempt += 1;
                    tracing::warn!(
                        op,
                        attempt,
                        delay_ms,
                        wait_ms = wait_started.elapsed().as_millis(),
                        error = %e,
                        "sqlite busy on BEGIN IMMEDIATE, retrying"
                    );
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                Err(e) => {
                    tracing::warn!(
                        op,
                        retries = attempt,
                        wait_ms = wait_started.elapsed().as_millis(),
                        error = %e,
                        "sqlite BEGIN IMMEDIATE failed"
                    );
                    return Err(backend(e));
                }
            }
        }
    }

    /// Runs a single-statement write with `SQLITE_BUSY` retry and duration logging. `f` must
    /// run on `write_pool` (one acquire per call), which serializes it with other writes.
    pub(crate) async fn run_write<T, F, Fut>(
        &self,
        op: &'static str,
        mut f: F,
    ) -> Result<T, StoreError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<T, StoreError>>,
    {
        let wait_started = Instant::now();
        let mut attempt = 0usize;
        loop {
            match f().await {
                Ok(val) => {
                    // Includes the wait for the writer connection.
                    let exec_ms = wait_started.elapsed().as_millis();
                    if exec_ms >= SLOW_TX_MS || attempt > 0 {
                        tracing::warn!(
                            op,
                            exec_ms,
                            retries = attempt,
                            "slow or retried sqlite write"
                        );
                    }
                    return Ok(val);
                }
                Err(e) if is_store_error_busy(&e) && attempt < BUSY_RETRY_DELAYS_MS.len() => {
                    let delay_ms = BUSY_RETRY_DELAYS_MS[attempt];
                    attempt += 1;
                    tracing::warn!(
                        op,
                        attempt,
                        delay_ms,
                        wait_ms = wait_started.elapsed().as_millis(),
                        error = %e,
                        "sqlite busy on write, retrying"
                    );
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                Err(e) => {
                    if is_store_error_busy(&e) || attempt > 0 {
                        tracing::warn!(
                            op,
                            retries = attempt,
                            wait_ms = wait_started.elapsed().as_millis(),
                            error = %e,
                            "sqlite write failed"
                        );
                    }
                    return Err(e);
                }
            }
        }
    }
}
