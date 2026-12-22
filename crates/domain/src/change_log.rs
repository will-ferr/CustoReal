//! Read-only access to the `change_log` table populated by migration
//! 0003's triggers. See that migration's own doc comment for what this
//! outbox is (and deliberately isn't yet): an ordered ledger of which rows
//! changed, with no snapshot of their columns and no sync protocol built
//! on top of it. Nothing in this module is wired into a Tauri command —
//! it exists so a future sync client has a tested primitive to build on,
//! not as a user-facing feature of its own.
//!
//! Three things a future sync design will still need to work out, noted
//! here (not in the migration itself — editing an already-applied
//! migration file changes the checksum sqlx recorded for it, which makes
//! every database that already ran it refuse to open) rather than guessed
//! at now:
//!   * This table has no pruning yet. A single sale alone already touches
//!     half a dozen rows across sale_orders/sale_order_items/
//!     stock_movements/items/item_lots/audit_log — a few hundred sales a
//!     day adds up to a few hundred thousand `change_log` rows a year,
//!     all carried in every future backup. Whatever eventually reads this
//!     table will need its own retention rule (e.g. "delete everything up
//!     to the sequence the sync server has already confirmed"), not an
//!     arbitrary row-count cap here that could discard something nobody
//!     has synced yet.
//!   * Restoring an older backup rewinds `change_log` (and the
//!     AUTOINCREMENT counter in `sqlite_sequence`) right along with every
//!     other table. A sync client holding a cursor past the restored
//!     point would then see *new* sequence numbers it has already
//!     processed, now describing entirely different rows. Whatever
//!     design eventually consumes this table will need its own way to
//!     detect "this database's history was rewound" — e.g. a
//!     `db_instance_id` regenerated on every restore (a natural fit for
//!     `commands::backup::restore_backup`'s already-written
//!     `restore_marker`) — and fall back to a full resync when it
//!     changes, rather than trusting the sequence number alone.
//!   * The four auto-bumping tables' (`users`/`items`/`recipes`/
//!     `fixed_costs`) update logging only fires when the application
//!     leaves `updated_at` untouched — see migration 0003's own comment
//!     on `trg_items_updated_at` and `change_log_tests.rs`'s
//!     `an_update_that_sets_updated_at_explicitly_is_not_logged_yet` for
//!     why, and why that's a real (if currently unused) gap an outbox
//!     can't have forever.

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
