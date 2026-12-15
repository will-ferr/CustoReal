use custoreal_domain::auth::AuthenticatedUser;
use custoreal_domain::DomainError;
use serde::Serialize;
use tauri::State;

use crate::state::AppState;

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
            | DomainError::WeakPassword { .. }
            | DomainError::InvalidArgument { .. }
            | DomainError::BootstrapRequiresEmptyUserTable
            | DomainError::BootstrapRequiresOwnerRole
            | DomainError::PaymentMethodNotFound { .. }
            | DomainError::InvalidBackupFile { .. }
            | DomainError::NoActivePricingParameters => AppError::Validation(err.to_string()),

            // Everything else can embed SQL text, a file path, or a raw
            // field name from internal row-decoding — never forwarded.
            DomainError::Database(_)
            | DomainError::Migration(_)
            | DomainError::Io { .. }
            | DomainError::InvalidDecimal { .. }
            | DomainError::InvalidEnum { .. }
            | DomainError::PasswordHash(_) => {
                eprintln!("[custoreal] internal error: {err}");
                AppError::Internal
            }
        }
    }
}

pub type AppResult<T> = Result<T, AppError>;

/// Every command that requires a logged-in user calls this first, instead
/// of accepting a user id/role as a plain argument — the frontend supplies
/// neither; both come from whoever last called the `login` command.
pub async fn require_session(state: &State<'_, AppState>) -> AppResult<AuthenticatedUser> {
    state
        .session
        .lock()
        .await
        .clone()
        .ok_or(AppError::NotAuthenticated)
}
