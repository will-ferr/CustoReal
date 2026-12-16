//! Integration tests for the stock engine against a real (in-memory)
//! SQLite database — these exercise the actual `BEGIN IMMEDIATE`
//! transaction behavior that unit tests on pure functions can't.

use chrono::NaiveDate;
use custoreal_domain::auth::{self, AuthenticatedUser, Role};
use custoreal_domain::models::{item, recipe, unit};
use custoreal_domain::{db, stock};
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

#[allow(clippy::too_many_arguments)]
async fn create_item(
    pool: &sqlx::SqlitePool,
    actor: &AuthenticatedUser,
    name: &str,
    item_type: item::ItemType,
    unit_id: i64,
    track_stock: bool,
    allow_negative_stock: bool,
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
            allow_negative_stock,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap()
}

async fn receive(
    pool: &sqlx::SqlitePool,
    actor: &AuthenticatedUser,
    item_id: &str,
    quantity: rust_decimal::Decimal,
    unit_cost: rust_decimal::Decimal,
) {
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

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_sales_never_oversell_or_corrupt_balance() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let unit_id = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let soda = create_item(&pool, &owner, "Refrigerante lata", item::ItemType::Revenda, unit_id, true, false).await;
    receive(&pool, &owner, &soda.id, dec!(10), dec!(2)).await;

    // Twenty concurrent buyers racing for ten cans: exactly ten must
    // succeed, exactly ten must be told there's no stock, and the final
    // balance must land on exactly zero — never negative, never left over
    // from a lost update.
    let mut handles = Vec::new();
    for i in 0..20 {
        let pool = pool.clone();
        let item_id = soda.id.clone();
        handles.push(tokio::spawn(async move {
            stock::sell_item(
                &pool,
                stock::SaleRequest {
                    item_id,
                    quantity: dec!(1),
                    reference_type: "sale_order".to_string(),
                    reference_id: format!("order-{i}"),
                    created_by: None,
                },
            )
            .await
        }));
    }

    let mut successes = 0;
    let mut failures = 0;
    for handle in handles {
        match handle.await.unwrap() {
            Ok(()) => successes += 1,
            Err(_) => failures += 1,
        }
    }

    assert_eq!(successes, 10);
    assert_eq!(failures, 10);

    let final_item = item::find_by_id(&pool, &soda.id).await.unwrap().unwrap();
    assert_eq!(final_item.current_stock_qty, dec!(0));
}

#[tokio::test]
async fn selling_a_manufactured_item_consumes_ingredients_through_its_recipe_with_loss() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;
    let kg = unit::find_by_code(&pool, "KG").await.unwrap().unwrap().id;

    let ground_beef = create_item(&pool, &owner, "Carne moída", item::ItemType::Insumo, kg, true, false).await;
    receive(&pool, &owner, &ground_beef.id, dec!(100), dec!(30)).await;

    let burger = create_item(&pool, &owner, "X-Burger", item::ItemType::Fabricado, un, false, false).await;

    recipe::create(
        &pool,
        recipe::NewRecipe {
            item_id: burger.id.clone(),
            yield_qty: dec!(1),
            yield_unit_id: un,
            components: vec![recipe::NewComponent {
                component_item_id: ground_beef.id.clone(),
                quantity: dec!(0.2), // 200g of raw meat per burger
                unit_id: kg,
                loss_percent: dec!(20), // shrinks while cooking
            }],
        },
    )
    .await
    .unwrap();

    stock::sell_item(
        &pool,
        stock::SaleRequest {
            item_id: burger.id.clone(),
            quantity: dec!(2),
            reference_type: "sale_order".to_string(),
            reference_id: "order-1".to_string(),
            created_by: None,
        },
    )
    .await
    .unwrap();

    // consumption = (0.2 * 2) / (1 - 0.20) = 0.4 / 0.8 = 0.5 kg
    let after = item::find_by_id(&pool, &ground_beef.id).await.unwrap().unwrap();
    assert_eq!(after.current_stock_qty, dec!(99.5));
}

#[tokio::test]
async fn recipe_consumption_with_a_repeating_decimal_loss_factor_rounds_up_to_four_places() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let flour = create_item(&pool, &owner, "Farinha", item::ItemType::Insumo, un, true, false).await;
    receive(&pool, &owner, &flour.id, dec!(1000), dec!(1)).await;

    let bread = create_item(&pool, &owner, "Pão", item::ItemType::Fabricado, un, false, false).await;

    // 1 / 0.9 = 1.111... (non-terminating) — without rounding, this lands
    // in current_stock_qty/stock_movements/item_lots with far more than
    // the 4-place precision every other quantity in the system uses.
    recipe::create(
        &pool,
        recipe::NewRecipe {
            item_id: bread.id.clone(),
            yield_qty: dec!(1),
            yield_unit_id: un,
            components: vec![recipe::NewComponent {
                component_item_id: flour.id.clone(),
                quantity: dec!(1),
                unit_id: un,
                loss_percent: dec!(10),
            }],
        },
    )
    .await
    .unwrap();

    stock::sell_item(
        &pool,
        stock::SaleRequest {
            item_id: bread.id.clone(),
            quantity: dec!(1),
            reference_type: "sale_order".to_string(),
            reference_id: "order-1".to_string(),
            created_by: None,
        },
    )
    .await
    .unwrap();

    let after = item::find_by_id(&pool, &flour.id).await.unwrap().unwrap();
    // 1000 - ceil4(1 / 0.9) = 1000 - 1.1112 = 998.8888
    assert_eq!(after.current_stock_qty, dec!(998.8888));
}

#[tokio::test]
async fn item_allowing_negative_stock_can_be_oversold() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let unit_id = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let item_allowing_backorder =
        create_item(&pool, &owner, "Item sob encomenda", item::ItemType::Revenda, unit_id, true, true).await;
    receive(&pool, &owner, &item_allowing_backorder.id, dec!(5), dec!(1)).await;

    stock::sell_item(
        &pool,
        stock::SaleRequest {
            item_id: item_allowing_backorder.id.clone(),
            quantity: dec!(10),
            reference_type: "sale_order".to_string(),
            reference_id: "order-1".to_string(),
            created_by: None,
        },
    )
    .await
    .unwrap();

    let after = item::find_by_id(&pool, &item_allowing_backorder.id).await.unwrap().unwrap();
    assert_eq!(after.current_stock_qty, dec!(-5));
}

#[tokio::test]
async fn item_without_negative_stock_rejects_overselling() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let unit_id = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let controlled_item =
        create_item(&pool, &owner, "Item controlado", item::ItemType::Revenda, unit_id, true, false).await;
    receive(&pool, &owner, &controlled_item.id, dec!(3), dec!(1)).await;

    let result = stock::sell_item(
        &pool,
        stock::SaleRequest {
            item_id: controlled_item.id.clone(),
            quantity: dec!(4),
            reference_type: "sale_order".to_string(),
            reference_id: "order-1".to_string(),
            created_by: None,
        },
    )
    .await;

    assert!(matches!(
        result,
        Err(custoreal_domain::DomainError::InsufficientStock { .. })
    ));

    let after = item::find_by_id(&pool, &controlled_item.id).await.unwrap().unwrap();
    assert_eq!(after.current_stock_qty, dec!(3));
}

#[tokio::test]
async fn failed_recipe_consumption_rolls_back_every_component_decrement() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let plentiful = create_item(&pool, &owner, "Insumo abundante", item::ItemType::Insumo, un, true, false).await;
    receive(&pool, &owner, &plentiful.id, dec!(100), dec!(1)).await;

    let scarce = create_item(&pool, &owner, "Insumo escasso", item::ItemType::Insumo, un, true, false).await;
    receive(&pool, &owner, &scarce.id, dec!(1), dec!(1)).await;

    let combo = create_item(&pool, &owner, "Combo", item::ItemType::Fabricado, un, false, false).await;

    // The recipe needs 1 unit of each per combo sold — `plentiful` can
    // cover it, `scarce` cannot. Because both decrements happen inside the
    // same `BEGIN IMMEDIATE` transaction, `plentiful`'s decrement (applied
    // first) must be undone when `scarce`'s check fails afterwards.
    recipe::create(
        &pool,
        recipe::NewRecipe {
            item_id: combo.id.clone(),
            yield_qty: dec!(1),
            yield_unit_id: un,
            components: vec![
                recipe::NewComponent {
                    component_item_id: plentiful.id.clone(),
                    quantity: dec!(1),
                    unit_id: un,
                    loss_percent: dec!(0),
                },
                recipe::NewComponent {
                    component_item_id: scarce.id.clone(),
                    quantity: dec!(1),
                    unit_id: un,
                    loss_percent: dec!(0),
                },
            ],
        },
    )
    .await
    .unwrap();

    let result = stock::sell_item(
        &pool,
        stock::SaleRequest {
            item_id: combo.id.clone(),
            quantity: dec!(5),
            reference_type: "sale_order".to_string(),
            reference_id: "order-1".to_string(),
            created_by: None,
        },
    )
    .await;

    assert!(result.is_err());

    let plentiful_after = item::find_by_id(&pool, &plentiful.id).await.unwrap().unwrap();
    assert_eq!(
        plentiful_after.current_stock_qty,
        dec!(100),
        "the whole sale must roll back, not just the component that failed"
    );
}

#[tokio::test]
async fn receive_purchase_rejects_a_fractional_quantity_on_a_whole_units_only_item() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;
    let item = create_item(&pool, &owner, "Lata", item::ItemType::Revenda, un, true, false).await;

    let result = stock::receive_purchase(
        &pool,
        &owner,
        stock::PurchaseEntryRequest {
            item_id: item.id.clone(),
            quantity: dec!(2.5),
            unit_cost: dec!(1),
            lot_code: None,
            expiry_date: None,
            note: None,
        },
        reference_date(),
    )
    .await;

    assert!(matches!(
        result,
        Err(custoreal_domain::DomainError::FractionalQuantityNotAllowed { .. })
    ));
    let after = item::find_by_id(&pool, &item.id).await.unwrap().unwrap();
    assert_eq!(after.current_stock_qty, dec!(0), "a rejected entry must not be recorded");
}

#[tokio::test]
async fn receive_purchase_rejects_a_lot_that_already_expired() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;
    let item = create_item(&pool, &owner, "Iogurte", item::ItemType::Revenda, un, true, false).await;

    let result = stock::receive_purchase(
        &pool,
        &owner,
        stock::PurchaseEntryRequest {
            item_id: item.id.clone(),
            quantity: dec!(10),
            unit_cost: dec!(1),
            lot_code: Some("L1".to_string()),
            expiry_date: Some(reference_date().pred_opt().unwrap()),
            note: None,
        },
        reference_date(),
    )
    .await;

    assert!(matches!(
        result,
        Err(custoreal_domain::DomainError::InvalidArgument { field: "expiry_date", .. })
    ));
}

#[tokio::test]
async fn sell_item_rejects_a_fractional_quantity_on_a_whole_units_only_item() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;
    let item = create_item(&pool, &owner, "Lata", item::ItemType::Revenda, un, true, false).await;
    receive(&pool, &owner, &item.id, dec!(10), dec!(1)).await;

    let result = stock::sell_item(
        &pool,
        stock::SaleRequest {
            item_id: item.id.clone(),
            quantity: dec!(1.5),
            reference_type: "sale_order".to_string(),
            reference_id: "order-1".to_string(),
            created_by: None,
        },
    )
    .await;

    assert!(matches!(
        result,
        Err(custoreal_domain::DomainError::FractionalQuantityNotAllowed { .. })
    ));
    let after = item::find_by_id(&pool, &item.id).await.unwrap().unwrap();
    assert_eq!(after.current_stock_qty, dec!(10));
}

#[tokio::test]
async fn adjust_inventory_rejects_a_fractional_quantity_on_a_whole_units_only_item() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;
    let item = create_item(&pool, &owner, "Lata", item::ItemType::Revenda, un, true, false).await;

    let result = stock::adjust_inventory(
        &pool,
        &owner,
        stock::AdjustmentRequest {
            item_id: item.id.clone(),
            new_quantity: dec!(3.5),
            reason: "contagem".to_string(),
        },
    )
    .await;

    assert!(matches!(
        result,
        Err(custoreal_domain::DomainError::FractionalQuantityNotAllowed { .. })
    ));
}

#[tokio::test]
async fn list_movements_returns_newest_first_and_list_open_lots_skips_depleted_ones() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;
    let item = create_item(&pool, &owner, "Garrafa", item::ItemType::Revenda, un, true, false).await;

    stock::receive_purchase(
        &pool,
        &owner,
        stock::PurchaseEntryRequest {
            item_id: item.id.clone(),
            quantity: dec!(5),
            unit_cost: dec!(2),
            lot_code: Some("L1".to_string()),
            expiry_date: None,
            note: Some("primeira entrega".to_string()),
        },
        reference_date(),
    )
    .await
    .unwrap();

    stock::sell_item(
        &pool,
        stock::SaleRequest {
            item_id: item.id.clone(),
            quantity: dec!(5),
            reference_type: "sale_order".to_string(),
            reference_id: "order-1".to_string(),
            created_by: None,
        },
    )
    .await
    .unwrap();

    let movements = stock::list_movements(&pool, &item.id, 10).await.unwrap();
    assert_eq!(movements.len(), 2);
    assert_eq!(movements[0].movement_type, "saida_venda", "newest first");
    assert_eq!(movements[1].movement_type, "entrada_compra");
    assert_eq!(movements[1].note.as_deref(), Some("primeira entrega"));

    // The lot opened by the purchase was fully consumed by the sale (FEFO
    // draws it down to zero) — it must not show up as "open" stock.
    let lots = stock::list_open_lots(&pool, &item.id).await.unwrap();
    assert!(lots.is_empty());
}
