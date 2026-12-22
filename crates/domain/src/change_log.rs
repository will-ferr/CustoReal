//! Read-only access to the `change_log` table populated by migration
//! 0003's triggers. See that migration's own doc comment for what this
//! outbox is (and deliberately isn't yet): an ordered ledger of which rows
//! changed, with no snapshot of their columns and no sync protocol built
//! on top of it. Nothing in this module is wired into a Tauri command —
//! it exists so a future sync client has a tested primitive to build on,
//! not as a user-facing feature of its own.

use sqlx::SqlitePool;

use crate::error::DomainResult;

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ChangeLogEntry {
    pub sequence: i64,
    pub table_name: String,
    pub row_id: String,
    pub operation: String,
    pub changed_at: String,
}

/// Up to `limit` changes with `sequence` greater than `after`, oldest
/// first — the primitive a sync client would poll in a loop, remembering
/// the last `sequence` it has already processed as its own cursor between
/// runs.
pub async fn changes_since(pool: &SqlitePool, after: i64, limit: i64) -> DomainResult<Vec<ChangeLogEntry>> {
    let rows = sqlx::query_as::<_, ChangeLogEntry>(
        r#"
        SELECT sequence, table_name, row_id, operation, changed_at
        FROM change_log
        WHERE sequence > ?
        ORDER BY sequence ASC
        LIMIT ?
        "#,
    )
    .bind(after)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    Ok(rows)
}

/// The highest `sequence` ever assigned, or `0` if nothing has ever
/// changed — lets a brand-new sync client start "from now" instead of
/// replaying every row this database has ever had on its very first run.
///
/// Reads `sqlite_sequence` rather than `MAX(sequence)` over `change_log`
/// itself: once this table is ever pruned (see migration 0003's own
/// comment on unbounded growth), `MAX(sequence)` over a table that has
/// since been emptied back out would wrongly answer `0` again, handing
/// out a sequence number a previous prune cycle already used.
/// `sqlite_sequence` is SQLite's own record of the highest value an
/// AUTOINCREMENT column has ever reached, and survives rows being
/// deleted.
pub async fn latest_sequence(pool: &SqlitePool) -> DomainResult<i64> {
    let seq: Option<i64> =
        sqlx::query_scalar("SELECT seq FROM sqlite_sequence WHERE name = 'change_log'")
            .fetch_optional(pool)
            .await?;
    Ok(seq.unwrap_or(0))
}
