//! Carries a restore attempt's outcome across the process restart that
//! always follows it (see `commands::backup::restore_backup`). Nothing in
//! memory survives that restart, so this is a plain file in the app data
//! dir instead: written just before the old process exits, read and
//! deleted by the new one in `main` before anything else touches the
//! database.
//!
//! Two different consumers read it back, for two different reasons:
//!   * `main` writes a `database_restored`/`database_restore_failed` audit
//!     log row from it — the restore itself can't write its own audit row
//!     after a *successful* restore, since by then the audit_log table is
//!     whatever the backup contained, not the one the restore command was
//!     actually running against.
//!   * `commands::backup::take_restore_notice` hands an error message (if
//!     any) to the frontend once, so a failed restore is never silently
//!     invisible to the person who just triggered it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "restore-marker.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RestoreOutcome {
    Ok,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreMarker {
    pub outcome: RestoreOutcome,
    /// Deliberately **not** trusted as a real `users.id` foreign key by any
    /// reader of this marker — a successful restore may have just replaced
    /// the entire `users` table with an older one that never had this
    /// actor in it at all.
    pub actor_id: String,
    pub actor_username: String,
    pub backup_file_name: String,
    pub attempted_at: String,
    pub message: Option<String>,
}

fn marker_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(FILE_NAME)
}

/// Best-effort: a failure to write this marker must never be treated as a
/// reason to fail the restore (or the restart) it's merely trying to leave
/// a note about.
pub fn write(app_data_dir: &Path, marker: &RestoreMarker) {
    if let Ok(json) = serde_json::to_string_pretty(marker) {
        let _ = std::fs::write(marker_path(app_data_dir), json);
    }
}

/// Reads and deletes the marker, if any — "take" rather than "read" so a
/// second startup never re-processes (or re-shows) the same event twice.
pub fn take(app_data_dir: &Path) -> Option<RestoreMarker> {
    let path = marker_path(app_data_dir);
    let contents = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    serde_json::from_str(&contents).ok()
}
