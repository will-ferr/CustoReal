use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use custoreal_domain::auth::AuthenticatedUser;
use sqlx::SqlitePool;
use tokio::sync::Mutex;

/// A logged-in session plus when it was last used — [`crate::error::touch_session`]
/// is what enforces the idle timeout this `last_activity` field exists for.
pub struct SessionEntry {
    pub user: AuthenticatedUser,
    pub last_activity: Instant,
}

/// Per-username login failure tracking for [`crate::commands::auth::login`]'s
/// rate limit. Keyed by the same normalized (trimmed+lowercased) username
/// `authenticate` itself matches on. Deliberately in-memory only — it resets
/// on every app restart, which is fine for a brute-force *slowdown*, not a
/// durable lockout record. `last_attempt` is what lets stale entries (e.g.
/// from a script trying random usernames that never existed) be swept out
/// instead of growing this map forever — see `prune_stale_failures`.
pub struct LoginFailures {
    pub count: u32,
    pub locked_until: Option<Instant>,
    pub last_attempt: Instant,
}

/// Shared application state. `session` is the only place the identity of
/// "who is using the app right now" lives — the frontend is never trusted
/// to tell a command which user or role is acting; every command that
/// needs to know reads it from here via [`crate::error::require_session`].
pub struct AppState {
    pub pool: SqlitePool,
    pub db_path: PathBuf,
    pub session: Mutex<Option<SessionEntry>>,
    /// Held for the whole body of `login`, serializing every login attempt
    /// process-wide. The check-then-authenticate-then-increment sequence
    /// isn't otherwise atomic, so concurrent attempts could each see the
    /// failure count before any of them increments it and collectively
    /// exceed the limit. Login is rare enough (one person, occasionally)
    /// that serializing it costs nothing real.
    pub login_gate: Mutex<()>,
    pub login_failures: Mutex<HashMap<String, LoginFailures>>,
    /// Set once at startup (see `main`) if the *previous* process restarted
    /// after a restore attempt that failed — `None` in every other case.
    /// [`crate::commands::backup::take_restore_notice`] hands this to the
    /// frontend exactly once, then clears it, so refreshing the window
    /// doesn't keep re-showing a stale failure forever.
    pub restore_notice: Mutex<Option<String>>,
}
