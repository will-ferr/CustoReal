use std::time::{Duration, Instant};

use custoreal_domain::auth;
use tauri::State;

use crate::dto::UserDto;
use crate::error::{require_session, touch_session, AppError, AppResult};
use crate::state::{AppState, LoginFailures, SessionEntry};

/// After this many consecutive failed attempts for a given username, that
/// username is locked out for [`LOCKOUT_DURATION`]. Argon2id already makes
/// each individual attempt slow; this adds a coarser backstop so a script
/// hammering the login command on a shared till can't just brute-force
/// through however many guesses-per-second Argon2's cost settings allow.
const MAX_CONSECUTIVE_FAILURES: u32 = 5;
const LOCKOUT_DURATION: Duration = Duration::from_secs(30);

fn login_key(username: &str) -> String {
    username.trim().to_lowercase()
}

/// Verifies the given credentials and, on success, stores the resulting
/// `AuthenticatedUser` in backend-held session state — never in anything
/// the frontend could later hand back to another command instead of
/// re-authenticating.
#[tauri::command]
pub async fn login(state: State<'_, AppState>, username: String, password: String) -> AppResult<UserDto> {
    let key = login_key(&username);

    if let Some(record) = state.login_failures.lock().await.get(&key) {
        if let Some(locked_until) = record.locked_until {
            let now = Instant::now();
            if now < locked_until {
                let remaining = (locked_until - now).as_secs() + 1;
                return Err(AppError::Validation(format!(
                    "Muitas tentativas. Aguarde {remaining}s antes de tentar novamente."
                )));
            }
        }
    }

    match auth::authenticate(&state.pool, &username, &password).await {
        Ok(user) => {
            state.login_failures.lock().await.remove(&key);

            let dto = UserDto::from(&user);
            *state.session.lock().await = Some(SessionEntry {
                user,
                last_activity: Instant::now(),
            });
            Ok(dto)
        }
        Err(err) => {
            let mut failures = state.login_failures.lock().await;
            let record = failures.entry(key).or_insert(LoginFailures {
                count: 0,
                locked_until: None,
            });
            record.count += 1;
            if record.count >= MAX_CONSECUTIVE_FAILURES {
                record.locked_until = Some(Instant::now() + LOCKOUT_DURATION);
                record.count = 0;
            }
            Err(err.into())
        }
    }
}

#[tauri::command]
pub async fn logout(state: State<'_, AppState>) -> AppResult<()> {
    *state.session.lock().await = None;
    Ok(())
}

/// Lets the frontend ask "who, if anyone, is currently logged in?" on
/// startup — there is no other way for it to know, since the session lives
/// entirely in backend state and nothing about it is persisted to local
/// storage or any other frontend-controlled location. Also subject to the
/// same idle timeout as every other session read: an old, abandoned
/// session reported here as "still logged in" would be exactly the
/// shared-till handoff problem the timeout exists to prevent.
#[tauri::command]
pub async fn current_user(state: State<'_, AppState>) -> AppResult<Option<UserDto>> {
    Ok(touch_session(&state).await.as_ref().map(UserDto::from))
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
    *state.session.lock().await = Some(SessionEntry {
        user,
        last_activity: Instant::now(),
    });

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
    // An invalid role string here is a bad argument from this call's
    // caller, not an internal/corrupted-data problem — Role::parse's
    // InvalidEnum would otherwise fall through the generic DomainError
    // mapping into AppError::Internal, which logs it as unexpected and
    // tells the user "erro interno" for what is really just bad input.
    let role = auth::Role::parse(&role)
        .map_err(|_| AppError::Validation("perfil inválido".to_string()))?;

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
