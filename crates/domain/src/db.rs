use std::str::FromStr;
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteSynchronous};
use sqlx::SqlitePool;

use crate::error::DomainResult;

/// Opens the application database, enabling WAL journaling and a busy
/// timeout so concurrent writers queue instead of failing with
/// `SQLITE_BUSY`, then runs any pending migrations.
///
/// SQLite only ever allows one writer at a time; WAL mode lets readers keep
/// working against the last checkpoint while a writer holds the lock, which
/// is what we need for a responsive UI during a sale.
pub async fn connect(database_path: &str) -> DomainResult<SqlitePool> {
    let options = SqliteConnectOptions::from_str(database_path)?
        .create_if_missing(true)
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(5))
        .foreign_keys(true);

    // A single-writer store doesn't benefit from many pooled connections;
    // a handful lets concurrent reads proceed while a write is serialized.
    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(options)
        .await?;

    sqlx::migrate!("./migrations").run(&pool).await?;

    Ok(pool)
}

#[cfg(test)]
pub(crate) async fn connect_in_memory() -> DomainResult<SqlitePool> {
    // A shared in-memory cache keeps a single logical database visible
    // across multiple pooled connections for the duration of the test.
    connect("sqlite::memory:?cache=shared").await
}
