//! Integration tests for the point-of-sale checkout (crates/domain/src/sale)
//! against a real (in-memory) database — these exercise the actual
//! multi-line, single-transaction checkout and its cancellation/reversal,
//! not just the pure math.

use chrono::NaiveDate;
use custoreal_domain::auth::{self, AuthenticatedUser, Role};
use custoreal_domain::models::{item, recipe, unit};
use custoreal_domain::sale::{self, NewSaleRequest, SaleLineRequest};
use custoreal_domain::{db, stock, DomainError};
use rust_decimal_macros::dec;

fn reference_date() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 1, 1).unwrap()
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

async fn make_actor(pool: &sqlx::SqlitePool, owner: &AuthenticatedUser, username: &str, role: Role) -> AuthenticatedUser {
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

#[allow(clippy::too_many_arguments)]
async fn create_item(
    pool: &sqlx::SqlitePool,
    actor: &AuthenticatedUser,
    name: &str,
    item_type: item::ItemType,
    unit_id: i64,
    track_stock: bool,
) -> item::Item {
    item::create(
        pool,
        actor,
        item::NewItem {
            sku: None,
            barcode: None,
            name: name.to_string(),
            item_type,
            unit_id,
            track_stock,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap()
}

async fn receive(pool: &sqlx::SqlitePool, actor: &AuthenticatedUser, item_id: &str, quantity: rust_decimal::Decimal, unit_cost: rust_decimal::Decimal) {
    stock::receive_purchase(
        pool,
        actor,
        stock::PurchaseEntryRequest {
            item_id: item_id.to_string(),
            quantity,
            unit_cost,
            lot_code: None,
            expiry_date: None,
            note: None,
        },
        reference_date(),
    )
    .await
    .unwrap();
}

async fn set_sale_price(pool: &sqlx::SqlitePool, item_id: &str, price: rust_decimal::Decimal) {
    sqlx::query("UPDATE items SET sale_price = ? WHERE id = ?")
        .bind(custoreal_domain::money::to_text(price))
        .bind(item_id)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn finalize_sale_rings_up_a_direct_item_and_decrements_stock() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let soda = create_item(&pool, &owner, "Refrigerante", item::ItemType::Revenda, un, true).await;
    receive(&pool, &owner, &soda.id, dec!(50), dec!(2)).await;
    set_sale_price(&pool, &soda.id, dec!(5)).await;

    let receipt = sale::finalize_sale(
        &pool,
        &owner,
        NewSaleRequest {
            lines: vec![SaleLineRequest { item_id: soda.id.clone(), quantity: dec!(3) }],
            payment_method_id: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(receipt.total_amount, dec!(15));
    assert_eq!(receipt.lines.len(), 1);
    assert_eq!(receipt.lines[0].item_name, "Refrigerante");
    assert_eq!(receipt.lines[0].total_price, dec!(15));

    let after = item::find_by_id(&pool, &soda.id).await.unwrap().unwrap();
    assert_eq!(after.current_stock_qty, dec!(47));

    let recorded: (String, String) =
        sqlx::query_as("SELECT status, total_amount FROM sale_orders WHERE id = ?")
            .bind(&receipt.order_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(recorded.0, "finalizado");
    assert_eq!(recorded.1, "15");
}

#[tokio::test]
async fn finalize_sale_decomposes_a_fabricado_item_through_its_recipe() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;
    let kg = unit::find_by_code(&pool, "KG").await.unwrap().unwrap().id;

    let beef = create_item(&pool, &owner, "Carne moída", item::ItemType::Insumo, kg, true).await;
    receive(&pool, &owner, &beef.id, dec!(100), dec!(30)).await;

    let burger = create_item(&pool, &owner, "X-Burger", item::ItemType::Fabricado, un, false).await;
    set_sale_price(&pool, &burger.id, dec!(25)).await;

    recipe::create(
        &pool,
        recipe::NewRecipe {
            item_id: burger.id.clone(),
            yield_qty: dec!(1),
            yield_unit_id: un,
            components: vec![recipe::NewComponent {
                component_item_id: beef.id.clone(),
                quantity: dec!(0.2),
                unit_id: kg,
                loss_percent: dec!(0),
            }],
        },
    )
    .await
    .unwrap();

    let receipt = sale::finalize_sale(
        &pool,
        &owner,
        NewSaleRequest {
            lines: vec![SaleLineRequest { item_id: burger.id.clone(), quantity: dec!(2) }],
            payment_method_id: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(receipt.total_amount, dec!(50));

    let beef_after = item::find_by_id(&pool, &beef.id).await.unwrap().unwrap();
    assert_eq!(beef_after.current_stock_qty, dec!(99.6), "2 burgers * 0.2kg each");
}

#[tokio::test]
async fn finalize_sale_rolls_back_every_line_when_one_fails() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let soda = create_item(&pool, &owner, "Refrigerante", item::ItemType::Revenda, un, true).await;
    receive(&pool, &owner, &soda.id, dec!(10), dec!(2)).await;
    set_sale_price(&pool, &soda.id, dec!(5)).await;

    let scarce = create_item(&pool, &owner, "Item escasso", item::ItemType::Revenda, un, true).await;
    receive(&pool, &owner, &scarce.id, dec!(1), dec!(1)).await;
    set_sale_price(&pool, &scarce.id, dec!(3)).await;

    let result = sale::finalize_sale(
        &pool,
        &owner,
        NewSaleRequest {
            lines: vec![
                SaleLineRequest { item_id: soda.id.clone(), quantity: dec!(5) },
                SaleLineRequest { item_id: scarce.id.clone(), quantity: dec!(10) },
            ],
            payment_method_id: None,
        },
    )
    .await;

    assert!(matches!(result, Err(DomainError::InsufficientStock { .. })));

    let soda_after = item::find_by_id(&pool, &soda.id).await.unwrap().unwrap();
    assert_eq!(soda_after.current_stock_qty, dec!(10), "the first line must roll back too");

    let order_count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM sale_orders").fetch_one(&pool).await.unwrap();
    assert_eq!(order_count.0, 0, "a failed sale must not leave a partial order behind");
}

#[tokio::test]
async fn finalize_sale_rejects_an_empty_order() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    let result = sale::finalize_sale(
        &pool,
        &owner,
        NewSaleRequest { lines: vec![], payment_method_id: None },
    )
    .await;

    assert!(matches!(result, Err(DomainError::RequiredField { field: "itens" })));
}

#[tokio::test]
async fn finalize_sale_rejects_an_inactive_item() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let soda = create_item(&pool, &owner, "Refrigerante", item::ItemType::Revenda, un, true).await;
    receive(&pool, &owner, &soda.id, dec!(10), dec!(2)).await;
    item::set_active(&pool, &owner, &soda.id, false).await.unwrap();

    let result = sale::finalize_sale(
        &pool,
        &owner,
        NewSaleRequest {
            lines: vec![SaleLineRequest { item_id: soda.id.clone(), quantity: dec!(1) }],
            payment_method_id: None,
        },
    )
    .await;

    assert!(matches!(result, Err(DomainError::InactiveItem { .. })));
}

#[tokio::test]
async fn finalize_sale_rejects_an_item_with_no_price_set() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    // sale_price is left at its schema default of '0' — never set.
    let soda = create_item(&pool, &owner, "Refrigerante", item::ItemType::Revenda, un, true).await;
    receive(&pool, &owner, &soda.id, dec!(10), dec!(2)).await;

    let result = sale::finalize_sale(
        &pool,
        &owner,
        NewSaleRequest {
            lines: vec![SaleLineRequest { item_id: soda.id.clone(), quantity: dec!(1) }],
            payment_method_id: None,
        },
    )
    .await;

    assert!(matches!(result, Err(DomainError::ItemWithoutPrice { .. })));
    let unchanged = item::find_by_id(&pool, &soda.id).await.unwrap().unwrap();
    assert_eq!(unchanged.current_stock_qty, dec!(10), "a free sale must not be recorded");
}

#[tokio::test]
async fn finalize_sale_rounds_the_total_commercially_not_to_even() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let kg = unit::find_by_code(&pool, "KG").await.unwrap().unwrap().id;

    let cheese = create_item(&pool, &owner, "Queijo", item::ItemType::Revenda, kg, true).await;
    receive(&pool, &owner, &cheese.id, dec!(10), dec!(5)).await;
    set_sale_price(&pool, &cheese.id, dec!(1)).await;

    // 1 * 4.525 = 4.525 exactly, a genuine tie between 4.52 and 4.53.
    // Decimal's own default rounding (nearest, ties to even) would pick
    // 4.52 here (the even last digit) — commercial rounding (ties away
    // from zero) must pick 4.53 instead, so this specifically catches a
    // regression back to the Decimal default.
    let receipt = sale::finalize_sale(
        &pool,
        &owner,
        NewSaleRequest {
            lines: vec![SaleLineRequest { item_id: cheese.id.clone(), quantity: dec!(4.525) }],
            payment_method_id: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(receipt.lines[0].total_price, dec!(4.53));
    assert_eq!(receipt.total_amount, dec!(4.53));
}

#[tokio::test]
async fn finalize_sale_rejects_an_unknown_payment_method() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let soda = create_item(&pool, &owner, "Refrigerante", item::ItemType::Revenda, un, true).await;
    receive(&pool, &owner, &soda.id, dec!(10), dec!(2)).await;

    let result = sale::finalize_sale(
        &pool,
        &owner,
        NewSaleRequest {
            lines: vec![SaleLineRequest { item_id: soda.id.clone(), quantity: dec!(1) }],
            payment_method_id: Some(999_999),
        },
    )
    .await;

    assert!(matches!(result, Err(DomainError::PaymentMethodNotFound { .. })));
}

#[tokio::test]
async fn cancel_order_restores_stock_and_marks_the_order_cancelled() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let soda = create_item(&pool, &owner, "Refrigerante", item::ItemType::Revenda, un, true).await;
    receive(&pool, &owner, &soda.id, dec!(10), dec!(2)).await;
    set_sale_price(&pool, &soda.id, dec!(5)).await;

    let receipt = sale::finalize_sale(
        &pool,
        &owner,
        NewSaleRequest {
            lines: vec![SaleLineRequest { item_id: soda.id.clone(), quantity: dec!(4) }],
            payment_method_id: None,
        },
    )
    .await
    .unwrap();

    let mid = item::find_by_id(&pool, &soda.id).await.unwrap().unwrap();
    assert_eq!(mid.current_stock_qty, dec!(6));

    sale::cancel_order(&pool, &owner, &receipt.order_id, "cliente desistiu").await.unwrap();

    let after = item::find_by_id(&pool, &soda.id).await.unwrap().unwrap();
    assert_eq!(after.current_stock_qty, dec!(10), "the sold quantity must be fully restored");

    let status: (String,) = sqlx::query_as("SELECT status FROM sale_orders WHERE id = ?")
        .bind(&receipt.order_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status.0, "cancelado");

    let audit: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_log WHERE action = 'sale_cancelled' AND entity_id = ?",
    )
    .bind(&receipt.order_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audit.0, 1);
}

#[tokio::test]
async fn cancel_order_is_restricted_to_dono_or_gerente() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let cashier = make_actor(&pool, &owner, "caixa1", Role::Caixa).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let soda = create_item(&pool, &owner, "Refrigerante", item::ItemType::Revenda, un, true).await;
    receive(&pool, &owner, &soda.id, dec!(10), dec!(2)).await;
    set_sale_price(&pool, &soda.id, dec!(5)).await;

    let receipt = sale::finalize_sale(
        &pool,
        &cashier,
        NewSaleRequest {
            lines: vec![SaleLineRequest { item_id: soda.id.clone(), quantity: dec!(1) }],
            payment_method_id: None,
        },
    )
    .await
    .unwrap();

    let denied = sale::cancel_order(&pool, &cashier, &receipt.order_id, "motivo qualquer").await;
    assert!(matches!(denied, Err(DomainError::PermissionDenied { .. })));

    let unchanged = item::find_by_id(&pool, &soda.id).await.unwrap().unwrap();
    assert_eq!(unchanged.current_stock_qty, dec!(9), "a denied cancellation must not restore stock");
}

#[tokio::test]
async fn cancel_order_rejects_a_second_cancellation() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let soda = create_item(&pool, &owner, "Refrigerante", item::ItemType::Revenda, un, true).await;
    receive(&pool, &owner, &soda.id, dec!(10), dec!(2)).await;
    set_sale_price(&pool, &soda.id, dec!(5)).await;

    let receipt = sale::finalize_sale(
        &pool,
        &owner,
        NewSaleRequest {
            lines: vec![SaleLineRequest { item_id: soda.id.clone(), quantity: dec!(1) }],
            payment_method_id: None,
        },
    )
    .await
    .unwrap();

    sale::cancel_order(&pool, &owner, &receipt.order_id, "primeiro cancelamento").await.unwrap();
    let second = sale::cancel_order(&pool, &owner, &receipt.order_id, "segundo cancelamento").await;

    assert!(matches!(
        second,
        Err(DomainError::InvalidArgument { field: "status", .. })
    ));
}

#[tokio::test]
async fn cancel_order_rejects_an_unknown_order() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    let result = sale::cancel_order(&pool, &owner, "nao-existe", "motivo").await;
    assert!(matches!(result, Err(DomainError::SaleOrderNotFound { .. })));
}

#[tokio::test]
async fn cancel_order_rejects_a_blank_reason() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let soda = create_item(&pool, &owner, "Refrigerante", item::ItemType::Revenda, un, true).await;
    receive(&pool, &owner, &soda.id, dec!(10), dec!(2)).await;
    set_sale_price(&pool, &soda.id, dec!(5)).await;

    let receipt = sale::finalize_sale(
        &pool,
        &owner,
        NewSaleRequest {
            lines: vec![SaleLineRequest { item_id: soda.id.clone(), quantity: dec!(1) }],
            payment_method_id: None,
        },
    )
    .await
    .unwrap();

    let result = sale::cancel_order(&pool, &owner, &receipt.order_id, "   ").await;
    assert!(matches!(result, Err(DomainError::RequiredField { field: "reason" })));
}

#[tokio::test]
async fn list_recent_returns_newest_first() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let soda = create_item(&pool, &owner, "Refrigerante", item::ItemType::Revenda, un, true).await;
    receive(&pool, &owner, &soda.id, dec!(10), dec!(2)).await;
    set_sale_price(&pool, &soda.id, dec!(5)).await;

    let first = sale::finalize_sale(
        &pool,
        &owner,
        NewSaleRequest {
            lines: vec![SaleLineRequest { item_id: soda.id.clone(), quantity: dec!(1) }],
            payment_method_id: None,
        },
    )
    .await
    .unwrap();
    let second = sale::finalize_sale(
        &pool,
        &owner,
        NewSaleRequest {
            lines: vec![SaleLineRequest { item_id: soda.id.clone(), quantity: dec!(1) }],
            payment_method_id: None,
        },
    )
    .await
    .unwrap();

    let recent = sale::list_recent(&pool, 10).await.unwrap();
    assert_eq!(recent.len(), 2);
    assert_eq!(recent[0].id, second.order_id, "newest first");
    assert_eq!(recent[1].id, first.order_id);
    assert_eq!(recent[0].opened_by_username.as_deref(), Some("dono"));
}
