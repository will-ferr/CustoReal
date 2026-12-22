use std::path::PathBuf;

use custoreal_domain::auth::Action;
use custoreal_domain::backup;
use tauri::{AppHandle, State};

use crate::dto::BackupInfoDto;
use crate::error::{require_session, AppError, AppResult};
use crate::restore_marker::{self, RestoreMarker, RestoreOutcome};
use crate::state::AppState;

fn backups_dir(state: &AppState) -> PathBuf {
    app_data_dir(state).join("backups")
}

fn safety_copy_dir(state: &AppState) -> PathBuf {
    backups_dir(state).join("pre-restore")
}

fn app_data_dir(state: &AppState) -> PathBuf {
    state
        .db_path
        .parent()
        .expect("db_path always has a parent (the app data dir)")
        .to_path_buf()
}

/// `file_name` arrives as a plain IPC string argument rather than a value
/// the frontend is trusted to have derived purely from `list_backups`' own
/// output, so a path separator or `..` here is treated as a hostile attempt
/// to reach outside the backups folder rather than silently "working".
fn validate_backup_file_name(file_name: &str) -> AppResult<()> {
    if file_name.is_empty()
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name.contains("..")
    {
        return Err(AppError::Validation("nome de arquivo de backup inválido".to_string()));
    }
    Ok(())
}

#[tauri::command]
pub async fn create_backup(state: State<'_, AppState>) -> AppResult<BackupInfoDto> {
    let actor = require_session(&state).await?;
    let info = backup::create_backup_as(&state.pool, &actor, &backups_dir(&state)).await?;
    Ok(BackupInfoDto::from(&info))
}

#[tauri::command]
pub async fn list_backups(state: State<'_, AppState>) -> AppResult<Vec<BackupInfoDto>> {
    let actor = require_session(&state).await?;
    let backups = backup::list_backups(&actor, &backups_dir(&state))?;
    Ok(backups.iter().map(BackupInfoDto::from).collect())
}

/// The safety copies a previous restore left behind — surfaced separately
/// from [`list_backups`] so "undo my last restore" has its own, much
/// shorter list rather than being buried among routine backups.
#[tauri::command]
pub async fn list_restore_safety_copies(state: State<'_, AppState>) -> AppResult<Vec<BackupInfoDto>> {
    let actor = require_session(&state).await?;
    let copies = backup::list_safety_copies(&actor, &safety_copy_dir(&state))?;
    Ok(copies.iter().map(BackupInfoDto::from).collect())
}

/// `from_safety_copy` selects which folder `file_name` resolves against —
/// the regular backups folder, or the pre-restore safety copies left by an
/// earlier restore. Picking a safety copy is how someone undoes a restore
/// they didn't mean to do.
#[tauri::command]
pub async fn restore_backup(
    state: State<'_, AppState>,
    app_handle: AppHandle,
    file_name: String,
    from_safety_copy: bool,
) -> AppResult<()> {
    let actor = require_session(&state).await?;

    // Checked here, ahead of `backup::restore_backup_as`'s own identical
    // check below, specifically so an unauthorized caller is rejected
    // before this command ever closes the connection pool — once that
    // happens there's no going back short of the restart at the end of
    // this function, even if the backup file itself turns out to be
    // invalid.
    if !actor.role().allows(Action::RestoreBackup) {
        return Err(AppError::PermissionDenied);
    }

    validate_backup_file_name(&file_name)?;
    let source_dir = if from_safety_copy { safety_copy_dir(&state) } else { backups_dir(&state) };
    let backup_path = source_dir.join(&file_name);
    // Validated up front, before the pool is closed, so a bad backup file
    // just reports a validation error instead of leaving the live app
    // without a working database connection.
    backup::validate_backup(&backup_path).await?;

    let safety_dir = safety_copy_dir(&state);
    let app_data_dir = app_data_dir(&state);
    let attempted_at = chrono::Utc::now().to_rfc3339();

    // Required by `restore_backup_as`'s own precondition: swapping the
    // database file out from under an open connection corrupts it.
    // Nothing else needs this pool again — the process restarts
    // unconditionally below, whether or not the restore itself succeeds.
    state.pool.close().await;

    let result = backup::restore_backup_as(&actor, &state.db_path, &backup_path, &safety_dir).await;

    let marker = match result {
        Ok(_) => RestoreMarker {
            outcome: RestoreOutcome::Ok,
            actor_id: actor.id().to_string(),
            actor_username: actor.username().to_string(),
            backup_file_name: file_name.clone(),
            attempted_at,
            message: None,
        },
        Err(err) => {
            log::error!("restore_backup failed after closing the connection pool: {err}");
            // Routed through `AppError`'s own sanitization rather than
            // `err.to_string()` directly — a raw `DomainError::Io` can
            // embed a filesystem path, which this marker's message reaches
            // the frontend verbatim (see `take_restore_notice`), unlike a
            // normal command's return value.
            let safe_message = match AppError::from(err) {
                AppError::Validation(msg) => msg,
                _ => "Falha ao restaurar o backup. Veja os logs do aplicativo para detalhes.".to_string(),
            };
            RestoreMarker {
                outcome: RestoreOutcome::Error,
                actor_id: actor.id().to_string(),
                actor_username: actor.username().to_string(),
                backup_file_name: file_name.clone(),
                attempted_at,
                message: Some(safe_message),
            }
        }
    };
    restore_marker::write(&app_data_dir, &marker);

    // Never returns: a fresh process picks up whatever ended up on disk
    // through the normal startup path in `main`, with its own freshly
    // opened pool — see `record_restore_marker` there for how the marker
    // just written above is turned into an audit log row and (on failure)
    // a one-time notice for the frontend.
    app_handle.restart();
}

/// Hands back the message from a restore that failed on a *previous* run
/// of the app, if any, and clears it — see `restore_marker` and `main`'s
/// own `record_restore_marker`. Needs no session: a failed restore can
/// happen before anyone has logged back in, and the person who should see
/// it is whoever opens the app next, not specifically whoever ran it.
#[tauri::command]
pub async fn take_restore_notice(state: State<'_, AppState>) -> AppResult<Option<String>> {
    let mut guard = state.restore_notice.lock().await;
    Ok(guard.take())
}
