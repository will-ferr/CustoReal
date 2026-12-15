//! Integration tests for the fixed-cost catalog additions: list_all and
//! set_active. create()'s own validation/audit/permission behavior is
//! already covered by permissions_tests.rs and pricing_tests.rs.

use chrono::NaiveDate;
use custoreal_domain::auth::{self, AuthenticatedUser, Role};
use custoreal_domain::models::fixed_cost;
use custoreal_domain::{db, DomainError};
use rust_decimal_macros::dec;

async fn bootstrap(pool: &sqlx::SqlitePool) -> AuthenticatedUser {
    auth::bootstrap_owner(
        pool,
        auth::NewUser {
            username: "dono".to_string(),
            password: "senha-bem-forte".to_string(),
            role: Role::Dono,
        },
    )
    .await
    .unwrap();
    auth::authenticate(pool, "dono", "senha-bem-forte").await.unwrap()
}

async fn make_cashier(pool: &sqlx::SqlitePool, owner: &AuthenticatedUser) -> AuthenticatedUser {
    auth::create_user(
        pool,
        owner,
        auth::NewUser {
            username: "caixa1".to_string(),
            password: "senha-bem-forte".to_string(),
            role: Role::Caixa,
        },
    )
    .await
    .unwrap();
    auth::authenticate(pool, "caixa1", "senha-bem-forte").await.unwrap()
}

#[tokio::test]
async fn list_all_returns_every_cost_regardless_of_active_status() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    let rent_id = fixed_cost::create(
        &pool,
        &owner,
        fixed_cost::NewFixedCost {
            name: "Aluguel".to_string(),
            category: fixed_cost::FixedCostCategory::Aluguel,
            monthly_amount: dec!(3000),
            effective_from: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        },
    )
    .await
    .unwrap();

    fixed_cost::create(
        &pool,
        &owner,
        fixed_cost::NewFixedCost {
            name: "Energia".to_string(),
            category: fixed_cost::FixedCostCategory::Energia,
            monthly_amount: dec!(500),
            effective_from: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        },
    )
    .await
    .unwrap();

    fixed_cost::set_active(&pool, &owner, &rent_id, false).await.unwrap();

    let all = fixed_cost::list_all(&pool, &owner).await.unwrap();
    assert_eq!(all.len(), 2, "deactivated costs stay listed, not hidden");
    let rent = all.iter().find(|c| c.id == rent_id).unwrap();
    assert!(!rent.active);
}

#[tokio::test]
async fn set_active_is_restricted_and_audited() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let cashier = make_cashier(&pool, &owner).await;

    let id = fixed_cost::create(
        &pool,
        &owner,
        fixed_cost::NewFixedCost {
            name: "Aluguel".to_string(),
            category: fixed_cost::FixedCostCategory::Aluguel,
            monthly_amount: dec!(3000),
            effective_from: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        },
    )
    .await
    .unwrap();

    let denied = fixed_cost::set_active(&pool, &cashier, &id, false).await;
    assert!(matches!(denied, Err(DomainError::PermissionDenied { .. })));

    fixed_cost::set_active(&pool, &owner, &id, false).await.unwrap();

    let audit: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_log WHERE action = 'fixed_cost_deactivated' AND entity_id = ? AND user_id = ?",
    )
    .bind(&id)
    .bind(owner.id())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audit.0, 1);
}

#[tokio::test]
async fn list_all_is_restricted_to_view_financial_reports() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let cashier = make_cashier(&pool, &owner).await;

    let denied = fixed_cost::list_all(&pool, &cashier).await;
    assert!(matches!(denied, Err(DomainError::PermissionDenied { .. })));
}

#[tokio::test]
async fn set_active_on_an_unknown_id_fails_clearly() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    let result = fixed_cost::set_active(&pool, &owner, "does-not-exist", false).await;
    assert!(matches!(result, Err(DomainError::FixedCostNotFound { .. })));
}

#[tokio::test]
async fn deactivating_a_cost_removes_it_from_the_monthly_total() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let reference_date = NaiveDate::from_ymd_opt(2026, 1, 15).unwrap();

    let id = fixed_cost::create(
        &pool,
        &owner,
        fixed_cost::NewFixedCost {
            name: "Aluguel".to_string(),
            category: fixed_cost::FixedCostCategory::Aluguel,
            monthly_amount: dec!(3000),
            effective_from: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        },
    )
    .await
    .unwrap();

    assert_eq!(
        fixed_cost::sum_active_monthly_total(&pool, reference_date).await.unwrap(),
        dec!(3000)
    );

    fixed_cost::set_active(&pool, &owner, &id, false).await.unwrap();

    assert_eq!(
        fixed_cost::sum_active_monthly_total(&pool, reference_date).await.unwrap(),
        dec!(0)
    );
}
