//! Integration tests for the pricing service (crates/domain/src/pricing)
//! against a real (in-memory) database — these exercise the DB-orchestration
//! layer that engine.rs's pure unit tests can't reach: reading items,
//! recipes and parameters, and persisting a price_calculations row.

use chrono::NaiveDate;
use custoreal_domain::auth::{self, AuthenticatedUser, Role};
use custoreal_domain::models::{fixed_cost, item, pricing_params, recipe, unit};
use custoreal_domain::money::to_text;
use custoreal_domain::{db, pricing, stock, DomainError};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;

fn reference_date() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 1, 15).unwrap()
}

async fn bootstrap_owner(pool: &sqlx::SqlitePool) -> AuthenticatedUser {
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

async fn seed_fixed_cost_and_params(pool: &sqlx::SqlitePool, owner: &AuthenticatedUser) {
    fixed_cost::create(
        pool,
        owner,
        fixed_cost::NewFixedCost {
            name: "Aluguel".to_string(),
            category: fixed_cost::FixedCostCategory::Aluguel,
            monthly_amount: dec!(3000),
            effective_from: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        },
    )
    .await
    .unwrap();

    pricing_params::set_active(
        pool,
        owner,
        pricing_params::NewPricingParameters {
            tax_percent: dec!(6),
            default_loss_percent: dec!(5),
            target_margin_percent: dec!(20),
            estimated_monthly_sales_qty: dec!(300),
            default_payment_method_id: None,
            effective_from: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        },
        reference_date(),
    )
    .await
    .unwrap();
}

async fn set_sale_price(pool: &sqlx::SqlitePool, item_id: &str, price: rust_decimal::Decimal) {
    sqlx::query("UPDATE items SET sale_price = ? WHERE id = ?")
        .bind(to_text(price))
        .bind(item_id)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn happy_path_computes_recipe_cost_and_simulates_margin_against_a_practiced_price() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap_owner(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;
    let kg = unit::find_by_code(&pool, "KG").await.unwrap().unwrap().id;

    let ground_beef = item::create(
        &pool,
        &owner,
        item::NewItem {
            sku: None,
            barcode: None,
            name: "Carne moída".to_string(),
            item_type: item::ItemType::Insumo,
            unit_id: kg,
            track_stock: true,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap();
    stock::receive_purchase(
        &pool,
        stock::PurchaseEntryRequest {
            item_id: ground_beef.id.clone(),
            quantity: dec!(100),
            unit_cost: dec!(30),
            lot_code: None,
            expiry_date: None,
            created_by: None,
            note: None,
        },
        reference_date(),
    )
    .await
    .unwrap();

    let burger = item::create(
        &pool,
        &owner,
        item::NewItem {
            sku: None,
            barcode: None,
            name: "X-Burger".to_string(),
            item_type: item::ItemType::Fabricado,
            unit_id: un,
            track_stock: false,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap();
    set_sale_price(&pool, &burger.id, dec!(25)).await;

    recipe::create(
        &pool,
        recipe::NewRecipe {
            item_id: burger.id.clone(),
            yield_qty: dec!(1),
            yield_unit_id: un,
            components: vec![recipe::NewComponent {
                component_item_id: ground_beef.id.clone(),
                quantity: dec!(0.2),
                unit_id: kg,
                loss_percent: dec!(20),
            }],
        },
    )
    .await
    .unwrap();

    seed_fixed_cost_and_params(&pool, &owner).await;

    let result = pricing::calculate_and_record(&pool, &owner, &burger.id, reference_date())
        .await
        .unwrap();

    // direct cost = (0.2 * 30) / (1 - 0.20) = 6 / 0.8 = 7.50
    assert_eq!(result.direct_unit_cost, dec!(7.5000));
    assert!(result.recommended_price > Decimal::ZERO);
    assert!(result.warnings.is_empty());

    let margin = result
        .real_margin_percent
        .expect("a practiced price was set, so a margin must be simulated");
    // direct (7.50) + loss (~0.39) + fixed allocation (3000/300=10) +
    // tax (25*6%=1.5) = ~19.39 total cost against a price of 25 -> ~22.4%.
    // The exact figure isn't the point, just that it lands in a sane range.
    assert!(margin > dec!(15) && margin < dec!(30));

    let recorded: (String,) = sqlx::query_as(
        "SELECT real_margin_percent FROM price_calculations WHERE item_id = ?",
    )
    .bind(&burger.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(recorded.0, to_text(margin));
}

#[tokio::test]
async fn item_without_a_practiced_price_yet_gets_no_margin_but_still_a_recommendation() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap_owner(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let soda = item::create(
        &pool,
        &owner,
        item::NewItem {
            sku: None,
            barcode: None,
            name: "Refrigerante".to_string(),
            item_type: item::ItemType::Revenda,
            unit_id: un,
            track_stock: true,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap();
    // sale_price is left at its schema default of '0' — never set.
    stock::receive_purchase(
        &pool,
        stock::PurchaseEntryRequest {
            item_id: soda.id.clone(),
            quantity: dec!(50),
            unit_cost: dec!(2),
            lot_code: None,
            expiry_date: None,
            created_by: None,
            note: None,
        },
        reference_date(),
    )
    .await
    .unwrap();

    seed_fixed_cost_and_params(&pool, &owner).await;

    let result = pricing::calculate_and_record(&pool, &owner, &soda.id, reference_date())
        .await
        .unwrap();

    assert!(result.recommended_price > Decimal::ZERO);
    assert_eq!(result.real_margin_percent, None);

    let recorded: (Option<String>,) = sqlx::query_as(
        "SELECT real_margin_percent FROM price_calculations WHERE item_id = ?",
    )
    .bind(&soda.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(recorded.0, None);
}

#[tokio::test]
async fn manufactured_item_without_a_recipe_fails_clearly() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap_owner(&pool).await;
    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;

    let dish_without_recipe = item::create(
        &pool,
        &owner,
        item::NewItem {
            sku: None,
            barcode: None,
            name: "Prato sem ficha técnica".to_string(),
            item_type: item::ItemType::Fabricado,
            unit_id: un,
            track_stock: false,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap();

    seed_fixed_cost_and_params(&pool, &owner).await;

    let result = pricing::calculate_and_record(&pool, &owner, &dish_without_recipe.id, reference_date()).await;
    assert!(matches!(result, Err(DomainError::RecipeNotFound { .. })));
}

#[tokio::test]
async fn calculate_and_record_is_restricted_to_view_financial_reports() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap_owner(&pool).await;
    auth::create_user(
        &pool,
        &owner,
        auth::NewUser {
            username: "caixa1".to_string(),
            password: "senha-bem-forte".to_string(),
            role: Role::Caixa,
        },
    )
    .await
    .unwrap();
    let cashier = auth::authenticate(&pool, "caixa1", "senha-bem-forte").await.unwrap();

    let un = unit::find_by_code(&pool, "UN").await.unwrap().unwrap().id;
    let soda = item::create(
        &pool,
        &owner,
        item::NewItem {
            sku: None,
            barcode: None,
            name: "Refrigerante".to_string(),
            item_type: item::ItemType::Revenda,
            unit_id: un,
            track_stock: true,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap();
    seed_fixed_cost_and_params(&pool, &owner).await;

    let result = pricing::calculate_and_record(&pool, &cashier, &soda.id, reference_date()).await;
    assert!(matches!(result, Err(DomainError::PermissionDenied { .. })));

    let recorded_count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM price_calculations WHERE item_id = ?")
        .bind(&soda.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(recorded_count.0, 0, "a denied calculation must not be recorded either");
}
