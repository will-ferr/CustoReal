use sqlx::SqlitePool;
use uuid::Uuid;

use super::password;
use super::role::Role;
use crate::error::{DomainError, DomainResult};

pub struct NewUser {
    pub username: String,
    /// Plaintext — hashed inside `create_user` before it ever touches the
    /// database or an error message.
    pub password: String,
    pub role: Role,
}

pub struct AuthenticatedUser {
    pub id: String,
    pub username: String,
    pub role: Role,
}

/// Creates a staff account. Returns [`DomainError::UsernameTaken`] rather
/// than a raw UNIQUE-constraint violation, and [`DomainError::WeakPassword`]
/// (via `password::hash`) before anything is written if the password is too
/// short.
pub async fn create_user(pool: &SqlitePool, new_user: NewUser) -> DomainResult<String> {
    if new_user.username.trim().is_empty() {
        return Err(DomainError::RequiredField { field: "username" });
    }

    let password_hash = password::hash(&new_user.password)?;
    let id = Uuid::new_v4().to_string();

    let result = sqlx::query(
        "INSERT INTO users (id, username, password_hash, role) VALUES (?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&new_user.username)
    .bind(&password_hash)
    .bind(new_user.role.as_str())
    .execute(pool)
    .await;

    match result {
        Ok(_) => Ok(id),
        Err(sqlx::Error::Database(db_err)) if db_err.is_unique_violation() => {
            Err(DomainError::UsernameTaken {
                username: new_user.username,
            })
        }
        Err(other) => Err(other.into()),
    }
}

/// Verifies credentials against an active account. Deliberately returns
/// the same [`DomainError::InvalidCredentials`] whether the username
/// doesn't exist, the account is inactive, or the password is wrong — a
/// local desktop login screen has no business telling an attacker which
/// part of the pair they got wrong.
pub async fn authenticate(
    pool: &SqlitePool,
    username: &str,
    password: &str,
) -> DomainResult<AuthenticatedUser> {
    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT id, password_hash, role FROM users WHERE username = ? AND active = 1",
    )
    .bind(username)
    .fetch_optional(pool)
    .await?;

    let Some((id, password_hash, role_raw)) = row else {
        return Err(DomainError::InvalidCredentials);
    };

    if !password::verify(password, &password_hash)? {
        return Err(DomainError::InvalidCredentials);
    }

    Ok(AuthenticatedUser {
        id,
        username: username.to_string(),
        role: Role::parse(&role_raw)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    #[tokio::test]
    async fn creates_and_authenticates_a_user() {
        let pool = db::connect_in_memory().await.unwrap();

        create_user(
            &pool,
            NewUser {
                username: "gerente1".to_string(),
                password: "senha-bem-forte".to_string(),
                role: Role::Gerente,
            },
        )
        .await
        .unwrap();

        let authenticated = authenticate(&pool, "gerente1", "senha-bem-forte").await.unwrap();
        assert_eq!(authenticated.username, "gerente1");
        assert_eq!(authenticated.role, Role::Gerente);
    }

    #[tokio::test]
    async fn rejects_wrong_password_and_unknown_username_identically() {
        let pool = db::connect_in_memory().await.unwrap();

        create_user(
            &pool,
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
    async fn rejects_duplicate_usernames_with_a_clean_error() {
        let pool = db::connect_in_memory().await.unwrap();

        create_user(
            &pool,
            NewUser {
                username: "dono".to_string(),
                password: "senha-bem-forte".to_string(),
                role: Role::Dono,
            },
        )
        .await
        .unwrap();

        let result = create_user(
            &pool,
            NewUser {
                username: "dono".to_string(),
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

        let id = create_user(
            &pool,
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
