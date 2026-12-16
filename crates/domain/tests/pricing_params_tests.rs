//! Integration tests for pricing_params::set_active's validation — mirrors
//! the checks pricing::engine applies when the formula actually runs, so
//! bad parameters are rejected when saved instead of resurfacing later as
//! a confusing error on every subsequent price calculation.

use chrono::NaiveDate;
use custoreal_domain::auth::{self, AuthenticatedUser, Role};
use custoreal_domain::models::pricing_params::{self, NewPricingParameters};
use custoreal_domain::{db, DomainError};
use rust_decimal_macros::dec;

fn reference_date() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 6, 1).unwrap()
}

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

fn base_params() -> NewPricingParameters {
    NewPricingParameters {
        tax_percent: dec!(6),
        default_loss_percent: dec!(5),
        target_margin_percent: dec!(20),
        estimated_monthly_sales_qty: dec!(300),
        default_payment_method_id: None,
        effective_from: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
    }
}

#[tokio::test]
async fn accepts_well_formed_parameters() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    pricing_params::set_active(&pool, &owner, base_params(), reference_date())
        .await
        .unwrap();
}

#[tokio::test]
async fn rejects_a_future_effective_from() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    // set_active activates immediately regardless of effective_from, and
    // find_active ignores the column entirely — there is no scheduling
    // mechanism here, so a date after "today" would be silently treated
    // as effective now, not deferred as the date implies.
    let result = pricing_params::set_active(
        &pool,
        &owner,
        NewPricingParameters {
            effective_from: NaiveDate::from_ymd_opt(2026, 12, 25).unwrap(),
            ..base_params()
        },
        reference_date(),
    )
    .await;
    assert!(matches!(
        result,
        Err(DomainError::InvalidArgument { field: "effective_from", .. })
    ));
}

#[tokio::test]
async fn rejects_a_negative_tax_percent() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    let result = pricing_params::set_active(
        &pool,
        &owner,
        NewPricingParameters { tax_percent: dec!(-1), ..base_params() },
        reference_date(),
    )
    .await;
    assert!(matches!(result, Err(DomainError::InvalidPercentage { field: "tax_percent", .. })));
}

#[tokio::test]
async fn rejects_a_default_loss_percent_of_100_or_more() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    let result = pricing_params::set_active(
        &pool,
        &owner,
        NewPricingParameters { default_loss_percent: dec!(100), ..base_params() },
        reference_date(),
    )
    .await;
    assert!(matches!(
        result,
        Err(DomainError::InvalidPercentage { field: "default_loss_percent", .. })
    ));
}

#[tokio::test]
async fn rejects_a_non_positive_estimated_sales_volume() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    let result = pricing_params::set_active(
        &pool,
        &owner,
        NewPricingParameters { estimated_monthly_sales_qty: dec!(0), ..base_params() },
        reference_date(),
    )
    .await;
    assert!(matches!(result, Err(DomainError::NonPositiveQuantity { .. })));
}

#[tokio::test]
async fn rejects_a_tax_plus_margin_total_that_cannot_yield_a_price() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    let result = pricing_params::set_active(
        &pool,
        &owner,
        NewPricingParameters {
            tax_percent: dec!(50),
            target_margin_percent: dec!(50),
            ..base_params()
        },
        reference_date(),
    )
    .await;
    assert!(matches!(result, Err(DomainError::UnachievableMargin { .. })));
}

#[tokio::test]
async fn rejects_an_unknown_default_payment_method() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    let result = pricing_params::set_active(
        &pool,
        &owner,
        NewPricingParameters {
            default_payment_method_id: Some(999_999),
            ..base_params()
        },
        reference_date(),
    )
    .await;
    assert!(matches!(result, Err(DomainError::PaymentMethodNotFound { .. })));
}

#[tokio::test]
async fn rejects_a_deactivated_default_payment_method() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    // Seeded by migration 0002 — deactivate one to exercise the "exists
    // but inactive" path distinctly from "never existed".
    let pix_id: i64 = sqlx::query_scalar("SELECT id FROM payment_methods WHERE name = 'Pix'")
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE payment_methods SET active = 0 WHERE id = ?")
        .bind(pix_id)
        .execute(&pool)
        .await
        .unwrap();

    let result = pricing_params::set_active(
        &pool,
        &owner,
        NewPricingParameters {
            default_payment_method_id: Some(pix_id),
            ..base_params()
        },
        reference_date(),
    )
    .await;
    assert!(matches!(result, Err(DomainError::PaymentMethodNotFound { .. })));
}
