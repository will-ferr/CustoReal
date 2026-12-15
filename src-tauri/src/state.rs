use std::path::PathBuf;

use custoreal_domain::auth::AuthenticatedUser;
use sqlx::SqlitePool;
use tokio::sync::Mutex;

/// Shared application state. `session` is the only place the identity of
/// "who is using the app right now" lives — the frontend is never trusted
/// to tell a command which user or role is acting; every command that
/// needs to know reads it from here via [`crate::error::require_session`].
pub struct AppState {
    pub pool: SqlitePool,
    pub db_path: PathBuf,
    pub session: Mutex<Option<AuthenticatedUser>>,
}
