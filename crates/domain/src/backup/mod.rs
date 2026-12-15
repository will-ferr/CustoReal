//! Local backup and restore. Two different safety properties are at stake
//! here, so they're handled by two different mechanisms:
//!
//!   * **Backing up a live database** must never read a half-written page
//!     out from under a concurrent writer. `VACUUM INTO` (not a raw file
//!     copy) is SQLite's own answer to that — it always produces a single,
//!     fully checkpointed, self-consistent file.
//!   * **Restoring** overwrites the live file outright, which cannot be
//!     done safely while any connection still has it open. That part is
//!     synchronous, deliberately outside sqlx entirely, and takes its own
//!     safety copy of whatever it's about to overwrite before doing so.

use std::path::{Path, PathBuf};
use std::str::FromStr;

use chrono::Utc;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::SqlitePool;

use crate::error::{DomainError, DomainResult};

/// Tables this schema always creates — used to tell "a CustoReal database"
/// apart from an arbitrary, unrelated SQLite file during restore
/// validation. Not every table needs listing, just enough to be confident.
const EXPECTED_TABLES: &[&str] = &["items", "stock_movements", "price_calculations", "users"];

fn io_err(path: &Path, source: std::io::Error) -> DomainError {
    DomainError::Io {
        path: path.display().to_string(),
        source,
    }
}

fn utf8_path(path: &Path) -> DomainResult<&str> {
    path.to_str().ok_or_else(|| DomainError::InvalidBackupFile {
        reason: format!("caminho não é UTF-8 válido: {}", path.display()),
    })
}

/// Writes a complete, consistent snapshot of the live database to
/// `destination` via `VACUUM INTO`. Safe to run against a live WAL-mode
/// database with other connections open — it never produces a torn copy of
/// an in-progress write, unlike copying the `.db` file directly would.
pub async fn create_backup(pool: &SqlitePool, destination: &Path) -> DomainResult<()> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|e| io_err(parent, e))?;
    }

    // `VACUUM INTO` refuses to overwrite an existing file.
    if destination.exists() {
        std::fs::remove_file(destination).map_err(|e| io_err(destination, e))?;
    }

    sqlx::query("VACUUM INTO ?")
        .bind(utf8_path(destination)?)
        .execute(pool)
        .await?;

    Ok(())
}

/// The automated backup routine: writes a timestamped snapshot into
/// `backup_dir`, then deletes the oldest ones beyond `keep_last` — so
/// "backup automatizado" doesn't also mean unbounded disk growth over
/// months of daily backups.
pub async fn run_scheduled_backup(
    pool: &SqlitePool,
    backup_dir: &Path,
    keep_last: usize,
) -> DomainResult<PathBuf> {
    let filename = format!("custoreal-backup-{}.db", Utc::now().format("%Y%m%dT%H%M%S%.3fZ"));
    let destination = backup_dir.join(filename);

    create_backup(pool, &destination).await?;
    prune_old_backups(backup_dir, keep_last)?;

    Ok(destination)
}

fn prune_old_backups(backup_dir: &Path, keep_last: usize) -> DomainResult<()> {
    let mut backups: Vec<PathBuf> = std::fs::read_dir(backup_dir)
        .map_err(|e| io_err(backup_dir, e))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("custoreal-backup-") && name.ends_with(".db"))
        })
        .collect();

    // The timestamp is embedded in the filename in a zero-padded, sortable
    // format, so a plain lexicographic sort is also chronological order.
    backups.sort();

    if backups.len() > keep_last {
        for old in &backups[..backups.len() - keep_last] {
            std::fs::remove_file(old).map_err(|e| io_err(old, e))?;
        }
    }

    Ok(())
}

/// Opens `path` read-only and checks it is both a structurally sound
/// SQLite file (`PRAGMA integrity_check`) and actually a CustoReal database
/// (has the tables this schema creates) — restoring a corrupt file, or an
/// unrelated `.db` someone picked by mistake, must fail loudly here rather
/// than during (or after) overwriting the live database.
pub async fn validate_backup(path: &Path) -> DomainResult<()> {
    if !path.is_file() {
        return Err(DomainError::InvalidBackupFile {
            reason: format!("arquivo não encontrado: {}", path.display()),
        });
    }

    let options = SqliteConnectOptions::from_str(utf8_path(path)?)?.read_only(true);

    let pool = SqlitePool::connect_with(options)
        .await
        .map_err(|e| DomainError::InvalidBackupFile {
            reason: format!("não foi possível abrir o arquivo como banco SQLite: {e}"),
        })?;

    let integrity_check = async {
        // A file that isn't a SQLite database at all (garbage bytes, a
        // truncated copy) only fails here, not at `connect_with` above —
        // sqlx/SQLite opens the file handle lazily and only reads the
        // header on the first real statement. Map that failure to the same
        // InvalidBackupFile error a connect-time failure would produce,
        // rather than letting a raw sqlx::Error leak through.
        let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(&pool)
            .await
            .map_err(|e| DomainError::InvalidBackupFile {
                reason: format!("não é um arquivo SQLite válido: {e}"),
            })?;
        if integrity != "ok" {
            return Err(DomainError::InvalidBackupFile {
                reason: format!("verificação de integridade falhou: {integrity}"),
            });
        }

        for table in EXPECTED_TABLES {
            let exists: Option<String> = sqlx::query_scalar(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?",
            )
            .bind(table)
            .fetch_optional(&pool)
            .await?;

            if exists.is_none() {
                return Err(DomainError::InvalidBackupFile {
                    reason: format!(
                        "tabela esperada '{table}' não encontrada — não parece ser um backup do CustoReal"
                    ),
                });
            }
        }

        Ok(())
    }
    .await;

    pool.close().await;
    integrity_check
}

/// Replaces the live database file with `backup_path`'s contents.
///
/// **The caller must already have closed the connection pool for
/// `current_db_path`** (e.g. `pool.close().await`) before calling this —
/// swapping the file out from under open connections corrupts the
/// database. Validate `backup_path` with [`validate_backup`] first; this
/// function does not call it itself, so a caller that wants to show the
/// validation error separately from a restore error still can.
///
/// Before overwriting anything, this makes its own safety copy of whatever
/// is currently at `current_db_path` into `safety_copy_dir`, and returns
/// that copy's path — so a restore onto the wrong file, or from a backup
/// that turns out to be the wrong one, is itself recoverable.
///
/// Deliberately synchronous: this is a couple of whole-file copies, not a
/// database operation. A caller on an async hot path should run it inside
/// `tokio::task::spawn_blocking`.
pub fn restore_file(
    current_db_path: &Path,
    backup_path: &Path,
    safety_copy_dir: &Path,
) -> DomainResult<PathBuf> {
    if !backup_path.is_file() {
        return Err(DomainError::InvalidBackupFile {
            reason: format!("arquivo de backup não encontrado: {}", backup_path.display()),
        });
    }

    std::fs::create_dir_all(safety_copy_dir).map_err(|e| io_err(safety_copy_dir, e))?;
    let safety_copy_path =
        safety_copy_dir.join(format!("pre-restore-{}.db", Utc::now().format("%Y%m%dT%H%M%S%.3fZ")));

    if current_db_path.is_file() {
        std::fs::copy(current_db_path, &safety_copy_path).map_err(|e| io_err(current_db_path, e))?;

        // A WAL-mode database's most recent commits can still be sitting in
        // its `-wal` sidecar rather than the main file — closing the pool
        // normally triggers SQLite's own auto-checkpoint, but that's not
        // something this synchronous, sqlx-free function can verify. Carry
        // the sidecars along too so the safety copy is a complete snapshot
        // regardless: SQLite replays a `-wal` file automatically the next
        // time the copy is opened.
        for suffix in ["-wal", "-shm"] {
            let sidecar = PathBuf::from(format!("{}{suffix}", current_db_path.display()));
            if sidecar.is_file() {
                let safety_sidecar = PathBuf::from(format!("{}{suffix}", safety_copy_path.display()));
                std::fs::copy(&sidecar, &safety_sidecar).map_err(|e| io_err(&sidecar, e))?;
            }
        }
    }

    std::fs::copy(backup_path, current_db_path).map_err(|e| io_err(backup_path, e))?;

    // Stale WAL/SHM siblings from before the restore no longer correspond
    // to the restored file's content and must not be replayed on next open.
    for suffix in ["-wal", "-shm"] {
        let stale = PathBuf::from(format!("{}{suffix}", current_db_path.display()));
        if stale.is_file() {
            std::fs::remove_file(&stale).map_err(|e| io_err(&stale, e))?;
        }
    }

    Ok(safety_copy_path)
}
