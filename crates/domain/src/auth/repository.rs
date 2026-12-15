use sqlx::SqlitePool;
use uuid::Uuid;

use super::password;
use super::role::{Action, Role};
use crate::error::{DomainError, DomainResult};

pub struct NewUser {
    pub username: String,
    /// Plaintext — hashed inside `create_user`/`bootstrap_owner` before it
    /// ever touches the database or an error message.
    pub password: String,
    pub role: Role,
}

/// Proof that a username/password pair was actually verified. Fields are
/// private on purpose: the only way to get one of these is through
/// [`authenticate`] (or [`bootstrap_owner`], which only runs once, when
/// there is no one to authenticate against yet). Every function that
/// enforces a [`Role`]-gated permission or writes an audit trail takes
/// `&AuthenticatedUser` instead of a bare `Role` plus an optional id
/// string — a caller cannot claim a role, or an identity, it didn't
/// actually authenticate as.
#[derive(Clone)]
pub struct AuthenticatedUser {
    id: String,
    username: String,
    role: Role,
}

impl AuthenticatedUser {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn username(&self) -> &str {
        &self.username
    }

    /// The role this user held *at login*. A long-lived desktop session
    /// doesn't re-check this against the database on every action — if the
    /// owner deactivates this account or changes its role while it's still
    /// logged in, that session keeps acting under the old role until it
    /// authenticates again. Acceptable for a single-desktop app with no
    /// remote sessions to revoke out from under someone; a future
    /// multi-terminal build should reconsider this for the handful of
    /// actions where it'd matter (override_price, adjust_inventory,
    /// create_user).
    pub fn role(&self) -> Role {
        self.role
    }
}

/// Usernames are matched case-insensitively and trimmed, so " Dono" and
/// "dono" are the same account rather than two that collide confusingly or
/// silently fail to find each other. There is no schema-level CITEXT/
/// `COLLATE NOCASE` index backing this (Phase 2 scope) — normalizing at
/// this one boundary is what actually matters: every read and write goes
/// through it, so the column's own collation never gets a chance to diverge
/// from it.
fn normalize_username(username: &str) -> String {
    username.trim().to_lowercase()
}

async fn insert_user(pool: &SqlitePool, new_user: NewUser) -> DomainResult<String> {
    let username = normalize_username(&new_user.username);
    if username.is_empty() {
        return Err(DomainError::RequiredField { field: "username" });
    }

    let password_hash = password::hash(&new_user.password)?;
    let id = Uuid::new_v4().to_string();

    let result = sqlx::query(
        "INSERT INTO users (id, username, password_hash, role) VALUES (?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&username)
    .bind(&password_hash)
    .bind(new_user.role.as_str())
    .execute(pool)
    .await;

    match result {
        Ok(_) => Ok(id),
        Err(sqlx::Error::Database(db_err)) if db_err.is_unique_violation() => {
            Err(DomainError::UsernameTaken { username })
        }
        Err(other) => Err(other.into()),
    }
}

/// Creates a staff account. Restricted to whoever can [`Action::ManageUsers`]
/// — only the owner, per the role matrix — so account creation can't be
/// used to hand out any role (including Dono) without already holding the
/// right to do so.
pub async fn create_user(
    pool: &SqlitePool,
    actor: &AuthenticatedUser,
    new_user: NewUser,
) -> DomainResult<String> {
    actor.role().require(Action::ManageUsers)?;
    insert_user(pool, new_user).await
}

/// Whether the first-run ("create the owner account") screen should be
/// shown — true only for a brand-new installation with no accounts yet.
pub async fn any_user_exists(pool: &SqlitePool) -> DomainResult<bool> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(pool)
        .await?;
    Ok(count > 0)
}

/// Creates the very first account. There is necessarily no one with
/// [`Action::ManageUsers`] to authorize this the normal way the first time
/// CustoReal runs, so this path authorizes itself instead — by requiring
/// the `users` table to still be empty, and the new account to be a Dono
/// (the only role that could have created itself in the normal flow).
/// Fails for every call after the first.
///
/// The emptiness check and the insert happen as one statement
/// (`INSERT ... SELECT ... WHERE NOT EXISTS`), not a separate `SELECT
/// COUNT(*)` followed by an `INSERT` — two callers racing to bootstrap at
/// the same time (e.g. a double-clicked "first run" button) would otherwise
/// both pass the count check before either had inserted anything, and both
/// would succeed in creating a Dono.
pub async fn bootstrap_owner(pool: &SqlitePool, new_owner: NewUser) -> DomainResult<String> {
    if new_owner.role != Role::Dono {
        return Err(DomainError::BootstrapRequiresOwnerRole);
    }

    let username = normalize_username(&new_owner.username);
    if username.is_empty() {
        return Err(DomainError::RequiredField { field: "username" });
    }

    let password_hash = password::hash(&new_owner.password)?;
    let id = Uuid::new_v4().to_string();

    let result = sqlx::query(
        r#"
        INSERT INTO users (id, username, password_hash, role)
        SELECT ?, ?, ?, 'dono'
        WHERE NOT EXISTS (SELECT 1 FROM users)
        "#,
    )
    .bind(&id)
    .bind(&username)
    .bind(&password_hash)
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(DomainError::BootstrapRequiresEmptyUserTable);
    }

    Ok(id)
}

/// Verifies credentials against an active account. Deliberately returns
/// the same [`DomainError::InvalidCredentials`] whether the username
/// doesn't exist, the account is inactive, or the password is wrong — a
/// local desktop login screen has no business telling an attacker which
/// part of the pair they got wrong. Also spends roughly the same amount of
/// time either way: a nonexistent username still runs one Argon2
/// computation (hashing a fixed dummy password) before returning, so the
/// *username-doesn't-exist* and *username-exists-wrong-password* cases
/// aren't distinguishable by response latency — Argon2 is specifically the
/// expensive part being timed, so skipping it is what would leak the
/// username's existence.
pub async fn authenticate(
    pool: &SqlitePool,
    username: &str,
    password: &str,
) -> DomainResult<AuthenticatedUser> {
    let normalized = normalize_username(username);

    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT id, password_hash, role FROM users WHERE username = ? AND active = 1",
    )
    .bind(&normalized)
    .fetch_optional(pool)
    .await?;

    let Some((id, password_hash, role_raw)) = row else {
        let _ = password::hash("time-equalizing-dummy-password");
        return Err(DomainError::InvalidCredentials);
    };

    if !password::verify(password, &password_hash)? {
        return Err(DomainError::InvalidCredentials);
    }

    Ok(AuthenticatedUser {
        id,
        username: normalized,
        role: Role::parse(&role_raw)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    async fn bootstrap_dono(pool: &SqlitePool) -> AuthenticatedUser {
        bootstrap_owner(
            pool,
            NewUser {
                username: "dono".to_string(),
                password: "senha-bem-forte".to_string(),
                role: Role::Dono,
            },
        )
        .await
        .unwrap();
        authenticate(pool, "dono", "senha-bem-forte").await.unwrap()
    }

    #[tokio::test]
    async fn bootstrap_then_owner_creates_further_users() {
        let pool = db::connect_in_memory().await.unwrap();
        let owner = bootstrap_dono(&pool).await;

        create_user(
            &pool,
            &owner,
            NewUser {
                username: "gerente1".to_string(),
                password: "senha-bem-forte".to_string(),
                role: Role::Gerente,
            },
        )
        .await
        .unwrap();

        let authenticated = authenticate(&pool, "gerente1", "senha-bem-forte").await.unwrap();
        assert_eq!(authenticated.username(), "gerente1");
        assert_eq!(authenticated.role(), Role::Gerente);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_bootstrap_attempts_create_exactly_one_owner() {
        let pool = db::connect_in_memory().await.unwrap();

        let mut handles = Vec::new();
        for i in 0..8 {
            let pool = pool.clone();
            handles.push(tokio::spawn(async move {
                bootstrap_owner(
                    &pool,
                    NewUser {
                        username: format!("dono-attempt-{i}"),
                        password: "senha-bem-forte".to_string(),
                        role: Role::Dono,
                    },
                )
                .await
            }));
        }

        let mut successes = 0;
        for handle in handles {
            if handle.await.unwrap().is_ok() {
                successes += 1;
            }
        }
        assert_eq!(successes, 1, "exactly one concurrent bootstrap attempt may succeed");

        let user_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(user_count, 1);
    }

    #[tokio::test]
    async fn bootstrap_fails_once_an_account_already_exists() {
        let pool = db::connect_in_memory().await.unwrap();
        bootstrap_dono(&pool).await;

        let second_attempt = bootstrap_owner(
            &pool,
            NewUser {
                username: "outro-dono".to_string(),
                password: "senha-bem-forte".to_string(),
                role: Role::Dono,
            },
        )
        .await;

        assert!(matches!(
            second_attempt,
            Err(DomainError::BootstrapRequiresEmptyUserTable)
        ));
    }

    #[tokio::test]
    async fn bootstrap_rejects_a_non_owner_role() {
        let pool = db::connect_in_memory().await.unwrap();

        let result = bootstrap_owner(
            &pool,
            NewUser {
                username: "caixa1".to_string(),
                password: "senha-bem-forte".to_string(),
                role: Role::Caixa,
            },
        )
        .await;

        assert!(matches!(result, Err(DomainError::BootstrapRequiresOwnerRole)));
    }

    #[tokio::test]
    async fn a_manager_cannot_create_accounts() {
        let pool = db::connect_in_memory().await.unwrap();
        let owner = bootstrap_dono(&pool).await;

        create_user(
            &pool,
            &owner,
            NewUser {
                username: "gerente1".to_string(),
                password: "senha-bem-forte".to_string(),
                role: Role::Gerente,
            },
        )
        .await
        .unwrap();
        let manager = authenticate(&pool, "gerente1", "senha-bem-forte").await.unwrap();

        let denied = create_user(
            &pool,
            &manager,
            NewUser {
                username: "caixa1".to_string(),
                password: "senha-bem-forte".to_string(),
                role: Role::Caixa,
            },
        )
        .await;

        assert!(matches!(denied, Err(DomainError::PermissionDenied { .. })));
    }

    #[tokio::test]
    async fn rejects_wrong_password_and_unknown_username_identically() {
        let pool = db::connect_in_memory().await.unwrap();
        let owner = bootstrap_dono(&pool).await;

        create_user(
            &pool,
            &owner,
            NewUser {
                username: "caixa1".to_string(),
                password: "senha-bem-forte".to_string(),
                role: Role::Caixa,
            },
        )
        .await
        .unwrap();

        let wrong_password = authenticate(&pool, "caixa1", "errada-123").await;
        let unknown_user = authenticate(&pool, "nao-existe", "qualquer-coisa").await;

        assert!(matches!(wrong_password, Err(DomainError::InvalidCredentials)));
        assert!(matches!(unknown_user, Err(DomainError::InvalidCredentials)));
    }

    #[tokio::test]
    async fn rejects_duplicate_usernames_with_a_clean_error_case_insensitively() {
        let pool = db::connect_in_memory().await.unwrap();
        let owner = bootstrap_dono(&pool).await;

        let result = create_user(
            &pool,
            &owner,
            NewUser {
                username: "  DONO  ".to_string(),
                password: "outra-senha-forte".to_string(),
                role: Role::Gerente,
            },
        )
        .await;

        assert!(matches!(result, Err(DomainError::UsernameTaken { .. })));
    }

    #[tokio::test]
    async fn an_inactive_account_cannot_authenticate() {
        let pool = db::connect_in_memory().await.unwrap();
        let owner = bootstrap_dono(&pool).await;

        let id = create_user(
            &pool,
            &owner,
            NewUser {
                username: "ex-funcionario".to_string(),
                password: "senha-bem-forte".to_string(),
                role: Role::Caixa,
            },
        )
        .await
        .unwrap();

        sqlx::query("UPDATE users SET active = 0 WHERE id = ?")
            .bind(&id)
            .execute(&pool)
            .await
            .unwrap();

        let result = authenticate(&pool, "ex-funcionario", "senha-bem-forte").await;
        assert!(matches!(result, Err(DomainError::InvalidCredentials)));
    }
}
