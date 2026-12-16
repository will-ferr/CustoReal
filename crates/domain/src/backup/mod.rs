//! Local backup and restore. Two different safety properties are at stake
//! here, so they're handled by two different mechanisms:
//!
//!   * **Backing up a live database** must never read a half-written page
//!     out from under a concurrent writer, and must never destroy a good
//!     existing backup if the write fails partway. `VACUUM INTO` (not a raw
//!     file copy) handles the first; writing to a temp file and renaming
//!     into place handles the second.
//!   * **Restoring** overwrites the live file outright, which cannot be
//!     done safely while any connection still has it open. That part is
//!     synchronous, deliberately outside sqlx entirely, takes its own
//!     safety copy of whatever it's about to overwrite, and swaps the file
//!     in via the same temp-file-then-rename pattern so a crash mid-restore
//!     can't leave a half-written database at `current_db_path`.

use std::path::{Path, PathBuf};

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

fn with_appended_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Copies `source` to `destination` via a same-directory temp file, fsync,
/// then an atomic rename — so a crash or power loss mid-copy leaves either
/// the old `destination` untouched or the fully-written new one, never a
/// half-written file in its place. The temp file lives next to
/// `destination` specifically so the final rename stays on one filesystem
/// (a rename across filesystems is not atomic, and on some platforms just
/// fails outright).
fn atomic_copy(source: &Path, destination: &Path) -> DomainResult<()> {
    let tmp_path = with_appended_suffix(destination, ".tmp");

    std::fs::copy(source, &tmp_path).map_err(|e| io_err(source, e))?;

    let file = std::fs::File::open(&tmp_path).map_err(|e| io_err(&tmp_path, e))?;
    file.sync_all().map_err(|e| io_err(&tmp_path, e))?;
    drop(file);

    std::fs::rename(&tmp_path, destination).map_err(|e| io_err(destination, e))
}

/// Writes a complete, consistent snapshot of the live database to
/// `destination` via `VACUUM INTO`. Safe to run against a live WAL-mode
/// database with other connections open — it never produces a torn copy of
/// an in-progress write, unlike copying the `.db` file directly would.
/// Writes to a temp file next to `destination` first and renames it into
/// place, so a failed/interrupted `VACUUM INTO` never destroys a
/// pre-existing good backup at that same path.
pub async fn create_backup(pool: &SqlitePool, destination: &Path) -> DomainResult<()> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|e| io_err(parent, e))?;
    }

    // VACUUM INTO refuses to write to a path that already exists — clear
    // out a stale temp file left behind by a previous call that panicked
    // or crashed between the VACUUM and the rename below.
    let tmp_path = with_appended_suffix(destination, ".tmp");
    if tmp_path.exists() {
        std::fs::remove_file(&tmp_path).map_err(|e| io_err(&tmp_path, e))?;
    }

    sqlx::query("VACUUM INTO ?")
        .bind(utf8_path(&tmp_path)?)
        .execute(pool)
        .await?;

    std::fs::rename(&tmp_path, destination).map_err(|e| io_err(destination, e))?;

    Ok(())
}

/// The automated backup routine: writes a timestamped snapshot into
/// `backup_dir`, then deletes the oldest ones beyond `keep_last` — so
/// "backup automatizado" doesn't also mean unbounded disk growth over
/// months of daily backups. `keep_last` must be at least 1: zero would
/// delete the backup this very call just finished writing.
pub async fn run_scheduled_backup(
    pool: &SqlitePool,
    backup_dir: &Path,
    keep_last: usize,
) -> DomainResult<PathBuf> {
    if keep_last == 0 {
        return Err(DomainError::InvalidArgument {
            field: "keep_last",
            reason: "deve ser pelo menos 1",
        });
    }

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
/// SQLite file (`PRAGMA integrity_check`), actually a CustoReal database
/// (has the tables this schema creates), and not from a *newer* CustoReal
/// than this binary — restoring a corrupt file, an unrelated `.db`, or a
/// backup whose schema has migrations this binary doesn't know how to run
/// must all fail loudly here rather than during (or after) overwriting the
/// live database.
pub async fn validate_backup(path: &Path) -> DomainResult<()> {
    if !path.is_file() {
        return Err(DomainError::InvalidBackupFile {
            reason: format!("arquivo não encontrado: {}", path.display()),
        });
    }

    // `.filename(path)` takes the path as-is rather than parsing it as a
    // URL the way `SqliteConnectOptions::from_str` would — a path with a
    // literal `?` or `#` in it (not unusual on Windows, e.g. a file picker
    // suggesting "Backup #2.db") is otherwise silently misread.
    let options = SqliteConnectOptions::new().filename(path).read_only(true);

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

        let backup_version: Option<i64> =
            sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations")
                .fetch_optional(&pool)
                .await
                .map_err(|e| DomainError::InvalidBackupFile {
                    reason: format!("não foi possível ler o histórico de migrações: {e}"),
                })?;

        let known_version = sqlx::migrate!("./migrations")
            .migrations
            .iter()
            .map(|m| m.version)
            .max()
            .unwrap_or(0);

        if let Some(backup_version) = backup_version {
            if backup_version > known_version {
                return Err(DomainError::InvalidBackupFile {
                    reason: format!(
                        "este backup foi criado por uma versão mais nova do CustoReal (migração {backup_version}, esta instalação conhece até a {known_version}) — atualize o aplicativo antes de restaurar"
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
/// Order of operations matters here and is deliberate:
///   1. Copy whatever is currently at `current_db_path` (plus any `-wal`/
///      `-shm` sidecars — a WAL database's most recent commits can still be
///      sitting there rather than in the main file) into `safety_copy_dir`,
///      so a restore onto the wrong file, or from the wrong backup, is
///      itself recoverable.
///   2. Delete `current_db_path`'s own `-wal`/`-shm` sidecars *before*
///      touching the main file. If this ran afterwards instead, a crash in
///      between would leave a freshly-restored main file sitting next to a
///      stale WAL from the *old* database, which SQLite would replay on
///      next open — corrupting the very thing that was just restored.
///   3. Copy the backup into place via [`atomic_copy`] (temp file + fsync +
///      rename), so a crash mid-copy leaves the previous file intact
///      instead of a truncated one.
///
/// Deliberately synchronous: this is a handful of whole-file operations,
/// not a database query. A caller on an async hot path should run it
/// inside `tokio::task::spawn_blocking`.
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

        for suffix in ["-wal", "-shm"] {
            let sidecar = with_appended_suffix(current_db_path, suffix);
            if sidecar.is_file() {
                let safety_sidecar = with_appended_suffix(&safety_copy_path, suffix);
                std::fs::copy(&sidecar, &safety_sidecar).map_err(|e| io_err(&sidecar, e))?;
            }
        }
    }

    for suffix in ["-wal", "-shm"] {
        let stale = with_appended_suffix(current_db_path, suffix);
        if stale.is_file() {
            std::fs::remove_file(&stale).map_err(|e| io_err(&stale, e))?;
        }
    }

    atomic_copy(backup_path, current_db_path)?;

    Ok(safety_copy_path)
}
