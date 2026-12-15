use custoreal_domain::auth;
use tauri::State;

use crate::dto::UserDto;
use crate::error::{require_session, AppResult};
use crate::state::AppState;

/// Verifies the given credentials and, on success, stores the resulting
/// `AuthenticatedUser` in backend-held session state — never in anything
/// the frontend could later hand back to another command instead of
/// re-authenticating.
#[tauri::command]
pub async fn login(state: State<'_, AppState>, username: String, password: String) -> AppResult<UserDto> {
    let user = auth::authenticate(&state.pool, &username, &password).await?;
    let dto = UserDto::from(&user);

    *state.session.lock().await = Some(user);

    Ok(dto)
}

#[tauri::command]
pub async fn logout(state: State<'_, AppState>) -> AppResult<()> {
    *state.session.lock().await = None;
    Ok(())
}

/// Lets the frontend ask "who, if anyone, is currently logged in?" on
/// startup — there is no other way for it to know, since the session lives
/// entirely in backend state and nothing about it is persisted to local
/// storage or any other frontend-controlled location.
#[tauri::command]
pub async fn current_user(state: State<'_, AppState>) -> AppResult<Option<UserDto>> {
    Ok(state.session.lock().await.as_ref().map(UserDto::from))
}

/// Used only by the first-run screen: succeeds exactly once, when the
/// `users` table is still empty, and creates the owner account used to
/// authorize every subsequent account creation.
#[tauri::command]
pub async fn bootstrap_owner(
    state: State<'_, AppState>,
    username: String,
    password: String,
) -> AppResult<UserDto> {
    auth::bootstrap_owner(
        &state.pool,
        auth::NewUser {
            username: username.clone(),
            password: password.clone(),
            role: auth::Role::Dono,
        },
    )
    .await?;

    // bootstrap_owner only returns the new row's id, not an authenticated
    // session — logging straight in afterwards re-runs the exact same
    // credential check `login` does, rather than minting a session from
    // data this command already happens to have on hand.
    let user = auth::authenticate(&state.pool, &username, &password).await?;
    let dto = UserDto::from(&user);
    *state.session.lock().await = Some(user);

    Ok(dto)
}

/// Whether the first-run flow should be shown — true only when no account
/// exists yet. A plain, unauthenticated read (there is nobody to
/// authenticate as before the first account exists).
#[tauri::command]
pub async fn needs_bootstrap(state: State<'_, AppState>) -> AppResult<bool> {
    Ok(!auth::any_user_exists(&state.pool).await?)
}

/// Creates a staff account. Restricted server-side (via
/// `Action::ManageUsers`, checked inside `auth::create_user` itself against
/// whoever `require_session` resolves the actor to be) to the owner — the
/// frontend sends only the new account's desired username/password/role,
/// never who is allowed to create it.
#[tauri::command]
pub async fn create_user(
    state: State<'_, AppState>,
    username: String,
    password: String,
    role: String,
) -> AppResult<()> {
    let actor = require_session(&state).await?;
    let role = auth::Role::parse(&role)?;

    auth::create_user(
        &state.pool,
        &actor,
        auth::NewUser {
            username,
            password,
            role,
        },
    )
    .await?;

    Ok(())
}
