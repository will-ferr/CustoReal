use std::time::{Duration, Instant};

use custoreal_domain::auth::AuthenticatedUser;
use custoreal_domain::DomainError;
use serde::Serialize;
use tauri::State;

use crate::state::AppState;

/// How long a session may sit idle before it's treated as logged out. A
/// shared till is the scenario this protects: the owner logs in, steps
/// away, and whoever uses the terminal next inherits their session instead
/// of landing back on the login screen.
const SESSION_IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// What the frontend is allowed to see when a command fails. Deliberately
/// not `DomainError` or any wrapper around it that forwards `.to_string()`
/// verbatim: some `DomainError` variants (`Database`, `Io`, ...) embed raw
/// SQL error text or filesystem paths, which have no business reaching a
/// webview that ultimately runs attacker-controllable JS if anything is
/// ever XSS'd. Every `DomainError` is explicitly sorted below into either
/// `Validation` (already a safe, pt-BR, user-actionable business-rule
/// message) or `Internal` (logged here, shown to the user as nothing more
/// than "erro interno").
#[derive(Debug, Serialize)]
#[serde(tag = "code", content = "message")]
pub enum AppError {
    NotAuthenticated,
    PermissionDenied,
    InvalidCredentials,
    NotFound,
    Validation(String),
    Internal,
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for AppError {}

impl From<DomainError> for AppError {
    fn from(err: DomainError) -> Self {
        match err {
            DomainError::InvalidCredentials => AppError::InvalidCredentials,
            DomainError::PermissionDenied { .. } => AppError::PermissionDenied,
            DomainError::ItemNotFound { .. } | DomainError::RecipeNotFound { .. } => {
                AppError::NotFound
            }

            // Business-rule violations: the DomainError Display message is
            // already pt-BR, already references only field names/values the
            // user supplied, and is exactly what the UI should show.
            DomainError::InsufficientStock { .. }
            | DomainError::NonPositiveQuantity { .. }
            | DomainError::InvalidPercentage { .. }
            | DomainError::NegativeValue { .. }
            | DomainError::RequiredField { .. }
            | DomainError::UnachievableMargin { .. }
            | DomainError::NonPositiveContributionMargin { .. }
            | DomainError::RecipeSelfReference { .. }
            | DomainError::RecipeUnitMismatch { .. }
            | DomainError::RecipeYieldUnitMismatch { .. }
            | DomainError::RecipeAlreadyExists { .. }
            | DomainError::WrongItemType { .. }
            | DomainError::UsernameTaken { .. }
            | DomainError::DuplicateValue { .. }
            | DomainError::FractionalQuantityNotAllowed { .. }
            | DomainError::ItemInUseByRecipe { .. }
            | DomainError::InactiveItemInRecipe { .. }
            | DomainError::FixedCostNotFound { .. }
            | DomainError::InvalidUserDecimal { .. }
            | DomainError::AmbiguousDecimalSeparator { .. }
            | DomainError::WeakPassword { .. }
            | DomainError::InvalidArgument { .. }
            | DomainError::BootstrapRequiresEmptyUserTable
            | DomainError::BootstrapRequiresOwnerRole
            | DomainError::PaymentMethodNotFound { .. }
            | DomainError::InvalidBackupFile { .. }
            | DomainError::InactiveItem { .. }
            | DomainError::SaleOrderNotFound { .. }
            | DomainError::ItemWithoutPrice { .. }
            | DomainError::NoActivePricingParameters => AppError::Validation(err.to_string()),

            // Everything else can embed SQL text, a file path, or a raw
            // field name from internal row-decoding — never forwarded.
            DomainError::Database(_)
            | DomainError::Migration(_)
            | DomainError::Io { .. }
            | DomainError::InvalidDecimal { .. }
            | DomainError::InvalidStoredDate { .. }
            | DomainError::InvalidEnum { .. }
            | DomainError::PasswordHash(_) => {
                // Captured by tauri-plugin-log (file + stdout) instead of a
                // bare eprintln! — in a release build there is no console
                // attached (windows_subsystem = "windows"), so eprintln!
                // output would otherwise go nowhere anyone could ever read.
                log::error!("internal error: {err}");
                AppError::Internal
            }
        }
    }
}

pub type AppResult<T> = Result<T, AppError>;

/// Returns the current session's user, if any — refreshing its activity
/// timestamp on the way out — or clears and returns `None` if it's been
/// idle past [`SESSION_IDLE_TIMEOUT`]. Called by every command that
/// represents an actual action/use of the app — counting as "activity" is
/// exactly the point. [`peek_session`] is the variant for a check that must
/// *not* count, like the frontend's periodic "is my session still alive?"
/// poll.
pub async fn touch_session(state: &State<'_, AppState>) -> Option<AuthenticatedUser> {
    let mut guard = state.session.lock().await;
    match guard.as_mut() {
        Some(entry) if entry.last_activity.elapsed() < SESSION_IDLE_TIMEOUT => {
            entry.last_activity = Instant::now();
            Some(entry.user.clone())
        }
        Some(_) => {
            *guard = None;
            None
        }
        None => None,
    }
}

/// Same expiry check as [`touch_session`], but never refreshes
/// `last_activity`. If this did touch the session, a frontend timer
/// polling it every N seconds to notice an expired session would itself
/// keep that session alive forever — the timeout would never actually be
/// reachable while the window stays open, which defeats the point of
/// having one.
pub async fn peek_session(state: &State<'_, AppState>) -> Option<AuthenticatedUser> {
    let mut guard = state.session.lock().await;
    match guard.as_ref() {
        Some(entry) if entry.last_activity.elapsed() < SESSION_IDLE_TIMEOUT => {
            Some(entry.user.clone())
        }
        Some(_) => {
            *guard = None;
            None
        }
        None => None,
    }
}

/// Every command that *requires* a logged-in user calls this first, instead
/// of accepting a user id/role as a plain argument — the frontend supplies
/// neither; both come from whoever last called the `login` command, and
/// only as long as that session hasn't gone idle.
pub async fn require_session(state: &State<'_, AppState>) -> AppResult<AuthenticatedUser> {
    touch_session(state).await.ok_or(AppError::NotAuthenticated)
}
