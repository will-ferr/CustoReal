//! Integration tests proving the role gates actually run before anything
//! is written — not just that `Role::allows` returns the right bool (that's
//! covered by auth::role's own unit tests), but that every call site that
//! should enforce it does, using real authenticated actors rather than a
//! bare `Role` a caller could claim for itself.

use chrono::NaiveDate;
use custoreal_domain::auth::{self, AuthenticatedUser, Role};
use custoreal_domain::models::{fixed_cost, item, pricing_params, unit};
use custoreal_domain::{db, stock, DomainError};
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

async fn make_actor(
    pool: &sqlx::SqlitePool,
    owner: &AuthenticatedUser,
    username: &str,
    role: Role,
) -> AuthenticatedUser {
    auth::create_user(
        pool,
        owner,
        auth::NewUser {
            username: username.to_string(),
            password: "senha-bem-forte".to_string(),
            role,
        },
    )
    .await
    .unwrap();
    auth::authenticate(pool, username, "senha-bem-forte").await.unwrap()
}

async fn create_revenda_item(pool: &sqlx::SqlitePool, actor: &AuthenticatedUser) -> item::Item {
    let unit_id = unit::find_by_code(pool, "UN").await.unwrap().unwrap().id;
    item::create(
        pool,
        actor,
        item::NewItem {
            sku: None,
            barcode: None,
            name: "Item de teste".to_string(),
            item_type: item::ItemType::Revenda,
            unit_id,
            track_stock: true,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn cashier_cannot_override_a_price_but_the_owner_can() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let cashier = make_actor(&pool, &owner, "caixa1", Role::Caixa).await;
    let test_item = create_revenda_item(&pool, &owner).await;

    let denied = item::override_price(&pool, &cashier, &test_item.id, dec!(9.90), "ajuste de concorrência").await;
    assert!(matches!(denied, Err(DomainError::PermissionDenied { .. })));

    // Denial must not have written anything.
    let unchanged = item::find_by_id(&pool, &test_item.id).await.unwrap().unwrap();
    assert_eq!(unchanged.sale_price, dec!(0));

    item::override_price(&pool, &owner, &test_item.id, dec!(9.90), "ajuste de concorrência")
        .await
        .unwrap();

    let updated = item::find_by_id(&pool, &test_item.id).await.unwrap().unwrap();
    assert_eq!(updated.sale_price, dec!(9.90));

    let audit: (i64, String) = sqlx::query_as(
        "SELECT COUNT(*), MAX(user_id) FROM audit_log WHERE action = 'price_override' AND entity_id = ?",
    )
    .bind(&test_item.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audit.0, 1);
    assert_eq!(audit.1, owner.id(), "audit row must record who actually authorized it");
}

#[tokio::test]
async fn stockroom_role_cannot_adjust_inventory_but_the_manager_can() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let stockroom = make_actor(&pool, &owner, "estoque1", Role::Estoque).await;
    let manager = make_actor(&pool, &owner, "gerente1", Role::Gerente).await;
    let test_item = create_revenda_item(&pool, &owner).await;

    stock::receive_purchase(
        &pool,
        stock::PurchaseEntryRequest {
            item_id: test_item.id.clone(),
            quantity: dec!(10),
            unit_cost: dec!(1),
            lot_code: None,
            expiry_date: None,
            created_by: None,
            note: None,
        },
        NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
    )
    .await
    .unwrap();

    let denied = stock::adjust_inventory(
        &pool,
        &stockroom,
        stock::AdjustmentRequest {
            item_id: test_item.id.clone(),
            new_quantity: dec!(7),
            reason: "contagem de inventário".to_string(),
        },
    )
    .await;
    assert!(matches!(denied, Err(DomainError::PermissionDenied { .. })));

    let unchanged = item::find_by_id(&pool, &test_item.id).await.unwrap().unwrap();
    assert_eq!(unchanged.current_stock_qty, dec!(10));

    stock::adjust_inventory(
        &pool,
        &manager,
        stock::AdjustmentRequest {
            item_id: test_item.id.clone(),
            new_quantity: dec!(7),
            reason: "contagem de inventário".to_string(),
        },
    )
    .await
    .unwrap();

    let updated = item::find_by_id(&pool, &test_item.id).await.unwrap().unwrap();
    assert_eq!(updated.current_stock_qty, dec!(7));
}

#[tokio::test]
async fn only_dono_or_gerente_can_manage_fixed_costs_and_pricing_parameters() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let cashier = make_actor(&pool, &owner, "caixa1", Role::Caixa).await;
    let manager = make_actor(&pool, &owner, "gerente1", Role::Gerente).await;
    let stockroom = make_actor(&pool, &owner, "estoque1", Role::Estoque).await;

    let denied_cost = fixed_cost::create(
        &pool,
        &cashier,
        fixed_cost::NewFixedCost {
            name: "Aluguel".to_string(),
            category: fixed_cost::FixedCostCategory::Aluguel,
            monthly_amount: dec!(2000),
            effective_from: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        },
    )
    .await;
    assert!(matches!(denied_cost, Err(DomainError::PermissionDenied { .. })));

    fixed_cost::create(
        &pool,
        &manager,
        fixed_cost::NewFixedCost {
            name: "Aluguel".to_string(),
            category: fixed_cost::FixedCostCategory::Aluguel,
            monthly_amount: dec!(2000),
            effective_from: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        },
    )
    .await
    .unwrap();

    let audit: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_log WHERE action = 'fixed_cost_created' AND user_id = ?",
    )
    .bind(manager.id())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audit.0, 1);

    let denied_params = pricing_params::set_active(
        &pool,
        &stockroom,
        pricing_params::NewPricingParameters {
            tax_percent: dec!(6),
            default_loss_percent: dec!(5),
            target_margin_percent: dec!(20),
            estimated_monthly_sales_qty: dec!(100),
            default_payment_method_id: None,
            effective_from: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        },
        NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
    )
    .await;
    assert!(matches!(denied_params, Err(DomainError::PermissionDenied { .. })));
}
