use std::collections::HashMap;
use std::time::{Duration, Instant};

use custoreal_domain::auth;
use tauri::State;

use crate::dto::UserDto;
use crate::error::{peek_session, require_session, AppError, AppResult};
use crate::state::{AppState, LoginFailures, SessionEntry};

/// After this many consecutive failed attempts for a given username, that
/// username is locked out for [`LOCKOUT_DURATION`]. Argon2id already makes
/// each individual attempt slow; this adds a coarser backstop so a script
/// hammering the login command on a shared till can't just brute-force
/// through however many guesses-per-second Argon2's cost settings allow.
const MAX_CONSECUTIVE_FAILURES: u32 = 5;
const LOCKOUT_DURATION: Duration = Duration::from_secs(30);

/// How long a failure record survives with no further attempts against
/// that username before `login` sweeps it out — without this, a script
/// trying a stream of usernames that never existed would grow
/// `AppState::login_failures` forever.
const FAILURE_RECORD_TTL: Duration = Duration::from_secs(10 * 60);

fn login_key(username: &str) -> String {
    username.trim().to_lowercase()
}

fn prune_stale_failures(failures: &mut HashMap<String, LoginFailures>) {
    let now = Instant::now();
    failures.retain(|_, record| {
        record.locked_until.is_some_and(|locked_until| locked_until > now)
            || now.duration_since(record.last_attempt) < FAILURE_RECORD_TTL
    });
}

/// Verifies the given credentials and, on success, stores the resulting
/// `AuthenticatedUser` in backend-held session state — never in anything
/// the frontend could later hand back to another command instead of
/// re-authenticating.
///
/// The whole body runs under `state.login_gate`, serializing every login
/// attempt: the check-then-authenticate-then-increment sequence below isn't
/// otherwise atomic, so N concurrent attempts could each read the same
/// failure count before any of them wrote it back, collectively sailing
/// past the limit. Login is rare enough that this costs nothing in
/// practice.
#[tauri::command]
pub async fn login(state: State<'_, AppState>, username: String, password: String) -> AppResult<UserDto> {
    let _gate = state.login_gate.lock().await;
    let key = login_key(&username);

    {
        let mut failures = state.login_failures.lock().await;
        prune_stale_failures(&mut failures);

        if let Some(record) = failures.get(&key) {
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
            let now = Instant::now();
            let record = failures.entry(key).or_insert(LoginFailures {
                count: 0,
                locked_until: None,
                last_attempt: now,
            });
            record.count += 1;
            record.last_attempt = now;
            if record.count >= MAX_CONSECUTIVE_FAILURES {
                record.locked_until = Some(now + LOCKOUT_DURATION);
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

/// Lets the frontend ask "who, if anyone, is currently logged in?" — on
/// startup, and from a periodic poll that notices an idle-timed-out session
/// and bounces back to the login screen. Uses `peek_session`, not
/// `touch_session`: a status check must not itself count as the activity
/// that keeps a session alive, or the idle timeout would never be
/// reachable while the window is simply left open and polling.
#[tauri::command]
pub async fn current_user(state: State<'_, AppState>) -> AppResult<Option<UserDto>> {
    Ok(peek_session(&state).await.as_ref().map(UserDto::from))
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
