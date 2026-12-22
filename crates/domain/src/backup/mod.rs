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

use chrono::{DateTime, Utc};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection, SqlitePool};

use crate::auth::{Action, AuthenticatedUser};
use crate::error::{DomainError, DomainResult};

/// Retention for the manually-triggered backups kept in the app's own
/// backups folder — generous enough that routine use over months won't
/// lose anything a store owner cares about, without unbounded disk growth.
pub const DEFAULT_KEEP_LAST: usize = 30;

/// Retention for the pre-restore safety copies a restore leaves behind.
/// Much smaller than [`DEFAULT_KEEP_LAST`] — these exist to undo a *recent*
/// restore mistake, not to be a second backup archive, so a handful is
/// plenty and keeps a string of restores from quietly filling the disk.
pub const SAFETY_COPY_KEEP_LAST: usize = 5;

const BACKUP_FILE_PREFIX: &str = "custoreal-backup-";
const SAFETY_COPY_FILE_PREFIX: &str = "pre-restore-";
const BACKUP_TIMESTAMP_FORMAT: &str = "%Y%m%dT%H%M%S%.3fZ";

/// One backup (or pre-restore safety copy) file as shown in the UI — just
/// enough to let someone pick which snapshot to restore without opening a
/// file browser.
#[derive(Debug, Clone)]
pub struct BackupInfo {
    pub file_name: String,
    pub created_at: DateTime<Utc>,
    pub size_bytes: u64,
}

/// Recovers the moment a backup file was actually written from its own
/// name — both [`run_scheduled_backup`] and [`restore_file`] bake an exact
/// UTC timestamp into the filename for exactly this purpose. Preferred over
/// the filesystem's own mtime, which a copy, a sync tool, or antivirus
/// scanning the folder can silently bump, scrambling "newest first" order
/// with no fault of the backup itself.
fn parse_timestamp_from_file_name(file_name: &str) -> Option<DateTime<Utc>> {
    let stem = file_name
        .strip_prefix(BACKUP_FILE_PREFIX)
        .or_else(|| file_name.strip_prefix(SAFETY_COPY_FILE_PREFIX))?
        .strip_suffix(".db")?;
    let naive = chrono::NaiveDateTime::parse_from_str(stem, BACKUP_TIMESTAMP_FORMAT).ok()?;
    Some(DateTime::from_naive_utc_and_offset(naive, Utc))
}

fn backup_info(path: &Path) -> DomainResult<BackupInfo> {
    let metadata = std::fs::metadata(path).map_err(|e| io_err(path, e))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| DomainError::InvalidBackupFile {
            reason: format!("nome de arquivo inválido: {}", path.display()),
        })?
        .to_string();

    let created_at = match parse_timestamp_from_file_name(&file_name) {
        Some(parsed) => parsed,
        None => {
            let modified = metadata.modified().map_err(|e| io_err(path, e))?;
            DateTime::<Utc>::from(modified)
        }
    };

    Ok(BackupInfo {
        file_name,
        created_at,
        size_bytes: metadata.len(),
    })
}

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

    let filename = format!("{BACKUP_FILE_PREFIX}{}.db", Utc::now().format(BACKUP_TIMESTAMP_FORMAT));
    let destination = backup_dir.join(filename);

    create_backup(pool, &destination).await?;
    prune_old_files(backup_dir, BACKUP_FILE_PREFIX, keep_last)?;

    Ok(destination)
}

/// Deletes the oldest `prefix`-named `.db` files in `dir` beyond
/// `keep_last` — shared by backup pruning ([`run_scheduled_backup`]) and
/// pre-restore safety-copy pruning ([`restore_backup_as`]), which only
/// differ in which prefix and retention count they use.
fn prune_old_files(dir: &Path, prefix: &str, keep_last: usize) -> DomainResult<()> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| io_err(dir, e))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(prefix) && name.ends_with(".db"))
        })
        .collect();

    // The timestamp is embedded in the filename in a zero-padded, sortable
    // format, so a plain lexicographic sort is also chronological order.
    files.sort();

    if files.len() > keep_last {
        for old in &files[..files.len() - keep_last] {
            std::fs::remove_file(old).map_err(|e| io_err(old, e))?;

            // A pruned file's own `-wal`/`-shm` sidecars (copied alongside
            // it by `restore_file`, for a pre-restore safety copy) would
            // otherwise survive as orphans with nothing left to reference
            // them.
            for suffix in ["-wal", "-shm"] {
                let sidecar = with_appended_suffix(old, suffix);
                if sidecar.is_file() {
                    std::fs::remove_file(&sidecar).map_err(|e| io_err(&sidecar, e))?;
                }
            }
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
    let safety_copy_path = safety_copy_dir.join(format!(
        "{SAFETY_COPY_FILE_PREFIX}{}.db",
        Utc::now().format(BACKUP_TIMESTAMP_FORMAT)
    ));

    if current_db_path.is_file() {
        std::fs::copy(current_db_path, &safety_copy_path).map_err(|e| io_err(current_db_path, e))?;

        for suffix in ["-wal", "-shm"] {
            let sidecar = with_appended_suffix(current_db_path, suffix);
            let safety_sidecar = with_appended_suffix(&safety_copy_path, suffix);
            // Checking `is_file()` first and then copying is a classic
            // TOCTOU gap, and not just a theoretical one here: the caller
            // just closed its connection pool (this function's own
            // precondition), and SQLite's real close-time WAL checkpoint
            // for `current_db_path` can still be finishing on a
            // background worker thread for a brief window after the
            // async `pool.close().await` call that was supposed to
            // precede this has already returned — observed directly
            // while testing this function (see
            // `restoring_from_a_source_with_its_own_wal_sidecar_carries_it_along`'s
            // own comment). Attempting the copy and only treating
            // "it's not there" as success — not as an error — closes
            // that gap instead of narrowing it.
            match std::fs::copy(&sidecar, &safety_sidecar) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(io_err(&sidecar, e)),
            }
        }
    }

    for suffix in ["-wal", "-shm"] {
        let stale = with_appended_suffix(current_db_path, suffix);
        // Same TOCTOU concern as above, same fix: attempt the removal
        // unconditionally and treat "already gone" as success.
        match std::fs::remove_file(&stale) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_err(&stale, e)),
        }
    }

    atomic_copy(backup_path, current_db_path)?;

    // A regular backup (written via `VACUUM INTO`) is always a single,
    // self-sufficient file — but `backup_path` can also be a pre-restore
    // safety copy, which was built by plain file copy above and so *can*
    // carry its own `-wal` with not-yet-checkpointed pages. Leaving that
    // behind would silently drop that data from the restore. Only `-wal`
    // travels, never `-shm`: that file is just SQLite's own in-memory
    // index onto *its* WAL, which SQLite rebuilds on first connection —
    // copying one in from a different file is exactly what SQLite's own
    // docs warn against, since it can describe a WAL that no longer
    // matches if anything about it changes in between.
    let backup_wal = with_appended_suffix(backup_path, "-wal");
    if backup_wal.is_file() {
        let restored_wal = with_appended_suffix(current_db_path, "-wal");
        std::fs::copy(&backup_wal, &restored_wal).map_err(|e| io_err(&backup_wal, e))?;
    }

    Ok(safety_copy_path)
}

/// Creates a backup in `backup_dir` on the actor's behalf, pruning down to
/// [`DEFAULT_KEEP_LAST`] — requires [`Action::ManageBackups`].
pub async fn create_backup_as(
    pool: &SqlitePool,
    actor: &AuthenticatedUser,
    backup_dir: &Path,
) -> DomainResult<BackupInfo> {
    actor.role().require(Action::ManageBackups)?;
    let path = run_scheduled_backup(pool, backup_dir, DEFAULT_KEEP_LAST).await?;
    let info = backup_info(&path)?;

    sqlx::query(
        r#"
        INSERT INTO audit_log (id, user_id, action, entity_type, entity_id, new_value_json)
        VALUES (?, ?, 'backup_created', 'backup', ?, ?)
        "#,
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(actor.id())
    .bind(&info.file_name)
    .bind(serde_json::json!({ "size_bytes": info.size_bytes }).to_string())
    .execute(pool)
    .await?;

    Ok(info)
}

/// Lists existing backups in `backup_dir`, newest first — requires
/// [`Action::ManageBackups`]. A `backup_dir` that doesn't exist yet (no
/// backup has ever been taken) is not an error, just an empty list.
pub fn list_backups(actor: &AuthenticatedUser, backup_dir: &Path) -> DomainResult<Vec<BackupInfo>> {
    actor.role().require(Action::ManageBackups)?;
    list_files_with_prefix(backup_dir, BACKUP_FILE_PREFIX)
}

/// Lists the pre-restore safety copies in `safety_copy_dir`, newest first
/// — same permission as [`list_backups`], since seeing them is no more
/// sensitive than seeing regular backups. Letting someone *restore* one is
/// a separate, Dono-only decision the caller makes by feeding one of these
/// file names back into [`restore_backup_as`].
pub fn list_safety_copies(
    actor: &AuthenticatedUser,
    safety_copy_dir: &Path,
) -> DomainResult<Vec<BackupInfo>> {
    actor.role().require(Action::ManageBackups)?;
    list_files_with_prefix(safety_copy_dir, SAFETY_COPY_FILE_PREFIX)
}

fn list_files_with_prefix(dir: &Path, prefix: &str) -> DomainResult<Vec<BackupInfo>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }

    let mut files: Vec<BackupInfo> = std::fs::read_dir(dir)
        .map_err(|e| io_err(dir, e))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(prefix) && name.ends_with(".db"))
        })
        .filter_map(|path| backup_info(&path).ok())
        .collect();

    files.sort_by_key(|b| std::cmp::Reverse(b.created_at));
    Ok(files)
}

/// Forces `current_db_path` into a state with no lingering connection and
/// no `-wal`/`-shm` sidecars before any raw file operation touches it.
///
/// `pool.close().await` on the *caller's* pool only guarantees that pool's
/// own connections are closed — the underlying SQLite connection's own
/// close-time WAL checkpoint can still be finishing on a background
/// worker thread for a brief window afterward (confirmed directly while
/// testing this module — see `backup_tests.rs`'s own comment on
/// `restoring_from_a_source_with_its_own_wal_sidecar_carries_it_along`).
/// [`restore_file`]'s precondition is that *nothing* still has
/// `current_db_path` open; treating a vanished sidecar file as success
/// (which it already does) only hides the symptom of that window, not
/// the window itself — a restore could still overwrite the main file (or
/// silently drop pages a late-finishing checkpoint had just written into
/// a freshly-restored `-wal`) while that lingering connection is still
/// live.
///
/// Switching a connection's own `journal_mode` to `DELETE` requires
/// SQLite to take an exclusive lock on the file, which it cannot do while
/// any other connection — including one only *finishing up* — still has
/// it open; the connection below blocks on exactly that (up to its own
/// `busy_timeout`) instead of this function merely guessing the window
/// has passed. Succeeding means nothing else can still be holding the
/// file, and (since `DELETE` mode keeps no WAL at all) there is no
/// `-wal`/`-shm` left for `restore_file` to race with in the first place.
/// A database that has never been opened yet (a path that doesn't exist)
/// has nothing to guard against and is skipped entirely.
async fn ensure_exclusive_access(current_db_path: &Path) -> DomainResult<()> {
    if !current_db_path.is_file() {
        return Ok(());
    }

    let options = SqliteConnectOptions::new()
        .filename(current_db_path)
        .busy_timeout(std::time::Duration::from_secs(3));

    // A single, dedicated `SqliteConnection` rather than a pool: a pool's
    // own `close()` is exactly the mechanism whose delayed, asynchronous
    // teardown this function exists to not depend on in the first place
    // (see this function's own doc comment) — on Linux that delay is
    // harmless here since DELETE mode leaves no WAL to race over, but on
    // Windows a still-lingering handle from it can make restore_file's
    // own rename fail with access denied instead. A single connection's
    // `close()` waits for its one worker thread to actually finish
    // `sqlite3_close()`, with nothing left to be delayed about.
    let mut conn = sqlx::sqlite::SqliteConnection::connect_with(&options).await?;

    let result: DomainResult<()> = async {
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").execute(&mut conn).await?;

        // Checked against the row the pragma itself returns, not just the
        // absence of an error: SQLite's own documentation says a
        // `journal_mode` switch that can't go through (an open
        // transaction, a different VFS, possibly other cases in a future
        // SQLite version) can just silently keep returning the original
        // mode instead of raising an error. A lock contention failure
        // (confirmed separately to actually raise "database is locked"
        // today) would already be caught by the `?` above; this guards
        // the quieter failure mode too.
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode=DELETE").fetch_one(&mut conn).await?;
        if !mode.eq_ignore_ascii_case("delete") {
            return Err(DomainError::Io {
                path: current_db_path.display().to_string(),
                source: std::io::Error::other(format!(
                    "não foi possível obter acesso exclusivo ao banco (modo de journal ainda é '{mode}')"
                )),
            });
        }

        Ok(())
    }
    .await;

    let _ = conn.close().await;
    result
}

/// Validates and restores `backup_path` onto `current_db_path` on the
/// actor's behalf — requires [`Action::RestoreBackup`]. Same precondition
/// as [`restore_file`]: the caller must already have closed the connection
/// pool for `current_db_path`. [`ensure_exclusive_access`] backstops that
/// precondition rather than trusting it outright — see its own doc
/// comment for why that trust alone isn't enough.
///
/// Calls the blocking [`restore_file`] directly rather than through
/// `spawn_blocking` — this crate deliberately has no runtime dependency of
/// its own (see this crate's `Cargo.toml`), and restore is a rare,
/// user-initiated action that a caller is expected to follow with a full
/// app restart anyway, not a hot path worth the extra plumbing for.
pub async fn restore_backup_as(
    actor: &AuthenticatedUser,
    current_db_path: &Path,
    backup_path: &Path,
    safety_copy_dir: &Path,
) -> DomainResult<PathBuf> {
    actor.role().require(Action::RestoreBackup)?;
    validate_backup(backup_path).await?;
    ensure_exclusive_access(current_db_path).await?;
    let safety_copy_path = restore_file(current_db_path, backup_path, safety_copy_dir)?;

    // Best-effort: a restore that worked must not be reported as failed
    // just because disk cleanup afterwards hit a snag — there will always
    // be another restore (or the next app restart's own prune) to catch up.
    let _ = prune_old_files(safety_copy_dir, SAFETY_COPY_FILE_PREFIX, SAFETY_COPY_KEEP_LAST);

    Ok(safety_copy_path)
}
