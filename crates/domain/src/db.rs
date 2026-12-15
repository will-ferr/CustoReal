use std::str::FromStr;
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteSynchronous};
use sqlx::SqlitePool;

use crate::error::DomainResult;

fn base_options(database_path: &str) -> DomainResult<SqliteConnectOptions> {
    Ok(SqliteConnectOptions::from_str(database_path)?
        .create_if_missing(true)
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(5))
        .foreign_keys(true))
}

/// Opens the application database, enabling WAL journaling and a busy
/// timeout so concurrent writers queue instead of failing with
/// `SQLITE_BUSY`, then runs any pending migrations.
///
/// SQLite only ever allows one writer at a time; WAL mode lets readers keep
/// working against the last checkpoint while a writer holds the lock, which
/// is what we need for a responsive UI during a sale.
pub async fn connect(database_path: &str) -> DomainResult<SqlitePool> {
    // A single-writer store doesn't benefit from many pooled connections;
    // a handful lets concurrent reads proceed while a write is serialized.
    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(base_options(database_path)?)
        .await?;

    sqlx::migrate!("./migrations").run(&pool).await?;

    Ok(pool)
}

/// Opens a throwaway, fully-migrated in-memory database. Gated behind the
/// `test-utils` feature (enabled for this crate's own test builds, and for
/// the integration tests under `tests/` via the self-referential
/// dev-dependency in Cargo.toml) so it never ships as part of the public
/// API an application/Tauri build links against.
#[cfg(feature = "test-utils")]
pub async fn connect_in_memory() -> DomainResult<SqlitePool> {
    // A *named* shared-cache in-memory database (`file:<name>?mode=memory&
    // cache=shared`) keeps a single logical database visible across every
    // pooled connection — unlike a bare `:memory:`, which is private to a
    // single connection and would make a second pooled connection see an
    // empty, unmigrated database. The name is randomized per call so that
    // tests running concurrently in the same process (the default for
    // `cargo test`) each get their own isolated database instead of all
    // colliding on one process-wide shared-cache slot.
    //
    // Pinning min_connections to 1 keeps one connection alive for the
    // pool's whole lifetime — SQLite drops a shared-cache memory database
    // the instant its last connection closes, which idle-reaping would
    // otherwise trigger mid-test.
    let db_name = uuid::Uuid::new_v4();
    let uri = format!("sqlite:file:custoreal-test-{db_name}?mode=memory&cache=shared");

    let pool = SqlitePoolOptions::new()
        .min_connections(1)
        .max_connections(8)
        .connect_with(base_options(&uri)?)
        .await?;

    sqlx::migrate!("./migrations").run(&pool).await?;

    Ok(pool)
}
