//! Integration tests for the item catalog CRUD added for the cadastros
//! screen: list_all, update_basic_info, set_active, permission
//! enforcement, and the validation each of those gained along the way.

use custoreal_domain::auth::{self, AuthenticatedUser, Role};
use custoreal_domain::models::{item, recipe, unit};
use custoreal_domain::{db, DomainError};
use rust_decimal_macros::dec;

async fn unit_id(pool: &sqlx::SqlitePool, code: &str) -> i64 {
    unit::find_by_code(pool, code).await.unwrap().unwrap().id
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

fn base_new_item(name: &str, unit_id: i64) -> item::NewItem {
    item::NewItem {
        sku: None,
        barcode: None,
        name: name.to_string(),
        item_type: item::ItemType::Revenda,
        unit_id,
        track_stock: true,
        allow_negative_stock: false,
        min_stock_qty: dec!(0),
    }
}

#[tokio::test]
async fn create_rejects_a_duplicate_sku_with_a_clean_error() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit_id(&pool, "UN").await;

    item::create(&pool, &owner, item::NewItem { sku: Some("SKU-1".to_string()), ..base_new_item("Produto A", un) })
        .await
        .unwrap();

    let result = item::create(
        &pool,
        &owner,
        item::NewItem { sku: Some("SKU-1".to_string()), ..base_new_item("Produto B", un) },
    )
    .await;

    assert!(matches!(result, Err(DomainError::DuplicateValue { field: "sku", .. })));
}

#[tokio::test]
async fn create_rejects_a_duplicate_barcode_with_a_clean_error() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit_id(&pool, "UN").await;

    item::create(
        &pool,
        &owner,
        item::NewItem { barcode: Some("7891234567890".to_string()), ..base_new_item("Produto A", un) },
    )
    .await
    .unwrap();

    let result = item::create(
        &pool,
        &owner,
        item::NewItem { barcode: Some("7891234567890".to_string()), ..base_new_item("Produto B", un) },
    )
    .await;

    assert!(matches!(
        result,
        Err(DomainError::DuplicateValue { field: "código de barras", .. })
    ));
}

#[tokio::test]
async fn create_rejects_an_unknown_unit_with_a_validation_error_not_a_raw_fk_failure() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    let result = item::create(&pool, &owner, base_new_item("Produto", 999_999)).await;

    assert!(matches!(
        result,
        Err(DomainError::InvalidArgument { field: "unit_id", .. })
    ));
}

#[tokio::test]
async fn create_rejects_a_fractional_min_stock_on_a_whole_units_only_type() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit_id(&pool, "UN").await; // UN does not allow fractions

    let result = item::create(
        &pool,
        &owner,
        item::NewItem { min_stock_qty: dec!(2.5), ..base_new_item("Produto", un) },
    )
    .await;

    assert!(matches!(result, Err(DomainError::FractionalQuantityNotAllowed { .. })));
}

#[tokio::test]
async fn create_and_update_trim_the_name() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit_id(&pool, "UN").await;

    let created = item::create(&pool, &owner, item::NewItem { name: "  Com Espaços  ".to_string(), ..base_new_item("x", un) })
        .await
        .unwrap();
    assert_eq!(created.name, "Com Espaços");

    item::update_basic_info(
        &pool,
        &owner,
        &created.id,
        item::ItemUpdate {
            name: "  Ainda Com Espaços  ".to_string(),
            sku: None,
            barcode: None,
            min_stock_qty: dec!(0),
            track_stock: true,
            allow_negative_stock: false,
        },
    )
    .await
    .unwrap();

    let updated = item::find_by_id(&pool, &created.id).await.unwrap().unwrap();
    assert_eq!(updated.name, "Ainda Com Espaços");
}

#[tokio::test]
async fn cashier_cannot_create_update_or_deactivate_catalog_items() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let cashier = make_cashier(&pool, &owner).await;
    let un = unit_id(&pool, "UN").await;

    let created_by_owner = item::create(&pool, &owner, base_new_item("Produto", un)).await.unwrap();

    let denied_create = item::create(&pool, &cashier, base_new_item("Outro", un)).await;
    assert!(matches!(denied_create, Err(DomainError::PermissionDenied { .. })));

    let denied_update = item::update_basic_info(
        &pool,
        &cashier,
        &created_by_owner.id,
        item::ItemUpdate {
            name: "Tentativa".to_string(),
            sku: None,
            barcode: None,
            min_stock_qty: dec!(0),
            track_stock: false,
            allow_negative_stock: true,
        },
    )
    .await;
    assert!(matches!(denied_update, Err(DomainError::PermissionDenied { .. })));

    let denied_deactivate = item::set_active(&pool, &cashier, &created_by_owner.id, false).await;
    assert!(matches!(denied_deactivate, Err(DomainError::PermissionDenied { .. })));

    // None of the denials should have written anything.
    let unchanged = item::find_by_id(&pool, &created_by_owner.id).await.unwrap().unwrap();
    assert_eq!(unchanged.name, "Produto");
    assert!(unchanged.track_stock);
    assert!(unchanged.active);
}

#[tokio::test]
async fn list_all_filters_by_item_type() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit_id(&pool, "UN").await;

    for (name, item_type) in [
        ("Refrigerante", item::ItemType::Revenda),
        ("Farinha", item::ItemType::Insumo),
        ("X-Burger", item::ItemType::Fabricado),
    ] {
        item::create(&pool, &owner, item::NewItem { item_type, ..base_new_item(name, un) })
            .await
            .unwrap();
    }

    let all = item::list_all(&pool, None).await.unwrap();
    assert_eq!(all.len(), 3);

    let only_insumos = item::list_all(&pool, Some(item::ItemType::Insumo)).await.unwrap();
    assert_eq!(only_insumos.len(), 1);
    assert_eq!(only_insumos[0].name, "Farinha");
}

#[tokio::test]
async fn update_basic_info_changes_editable_fields_but_not_type_or_unit() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit_id(&pool, "UN").await;

    let created = item::create(&pool, &owner, base_new_item("Nome Original", un)).await.unwrap();

    item::update_basic_info(
        &pool,
        &owner,
        &created.id,
        item::ItemUpdate {
            name: "Nome Corrigido".to_string(),
            sku: Some("SKU-NOVO".to_string()),
            barcode: Some("111".to_string()),
            min_stock_qty: dec!(5),
            track_stock: true,
            allow_negative_stock: true,
        },
    )
    .await
    .unwrap();

    let updated = item::find_by_id(&pool, &created.id).await.unwrap().unwrap();
    assert_eq!(updated.name, "Nome Corrigido");
    assert_eq!(updated.sku, Some("SKU-NOVO".to_string()));
    assert_eq!(updated.min_stock_qty, dec!(5));
    assert!(updated.allow_negative_stock);
    assert_eq!(updated.unit_id, un);
    assert_eq!(updated.item_type, item::ItemType::Revenda);

    let audit_count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_log WHERE action = 'item_stock_control_changed' AND entity_id = ?",
    )
    .bind(&created.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audit_count.0, 1, "flipping allow_negative_stock must be audited");
}

#[tokio::test]
async fn update_basic_info_on_a_missing_item_fails_clearly() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;

    let result = item::update_basic_info(
        &pool,
        &owner,
        "does-not-exist",
        item::ItemUpdate {
            name: "Qualquer".to_string(),
            sku: None,
            barcode: None,
            min_stock_qty: dec!(0),
            track_stock: true,
            allow_negative_stock: false,
        },
    )
    .await;

    assert!(matches!(result, Err(DomainError::ItemNotFound { .. })));
}

#[tokio::test]
async fn set_active_toggles_the_flag_and_writes_audit_entries() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit_id(&pool, "UN").await;

    let created = item::create(&pool, &owner, base_new_item("Item", un)).await.unwrap();
    assert!(created.active);

    item::set_active(&pool, &owner, &created.id, false).await.unwrap();
    let deactivated = item::find_by_id(&pool, &created.id).await.unwrap().unwrap();
    assert!(!deactivated.active);

    item::set_active(&pool, &owner, &created.id, true).await.unwrap();
    let reactivated = item::find_by_id(&pool, &created.id).await.unwrap().unwrap();
    assert!(reactivated.active);

    let audit_count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_log WHERE entity_id = ? AND action IN ('item_deactivated', 'item_reactivated')",
    )
    .bind(&created.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audit_count.0, 2);
}

#[tokio::test]
async fn set_active_false_is_refused_while_an_active_recipe_still_uses_the_item() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit_id(&pool, "UN").await;

    let flour = item::create(&pool, &owner, item::NewItem { item_type: item::ItemType::Insumo, ..base_new_item("Farinha", un) })
        .await
        .unwrap();
    let bread = item::create(&pool, &owner, item::NewItem { item_type: item::ItemType::Fabricado, ..base_new_item("Pão", un) })
        .await
        .unwrap();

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
                loss_percent: dec!(0),
            }],
        },
    )
    .await
    .unwrap();

    let result = item::set_active(&pool, &owner, &flour.id, false).await;
    assert!(matches!(
        result,
        Err(DomainError::ItemInUseByRecipe { used_by_name, .. }) if used_by_name == bread.name
    ));

    let unchanged = item::find_by_id(&pool, &flour.id).await.unwrap().unwrap();
    assert!(unchanged.active);
}

#[tokio::test]
async fn recipe_create_rejects_an_inactive_component() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit_id(&pool, "UN").await;

    let flour = item::create(&pool, &owner, item::NewItem { item_type: item::ItemType::Insumo, ..base_new_item("Farinha", un) })
        .await
        .unwrap();
    item::set_active(&pool, &owner, &flour.id, false).await.unwrap();

    let bread = item::create(&pool, &owner, item::NewItem { item_type: item::ItemType::Fabricado, ..base_new_item("Pão", un) })
        .await
        .unwrap();

    let result = recipe::create(
        &pool,
        recipe::NewRecipe {
            item_id: bread.id.clone(),
            yield_qty: dec!(1),
            yield_unit_id: un,
            components: vec![recipe::NewComponent {
                component_item_id: flour.id.clone(),
                quantity: dec!(1),
                unit_id: un,
                loss_percent: dec!(0),
            }],
        },
    )
    .await;

    assert!(matches!(
        result,
        Err(DomainError::InactiveItemInRecipe { item_id }) if item_id == flour.id
    ));
}

#[tokio::test]
async fn recipe_create_rejects_an_inactive_target_item() {
    let pool = db::connect_in_memory().await.unwrap();
    let owner = bootstrap(&pool).await;
    let un = unit_id(&pool, "UN").await;

    let flour = item::create(&pool, &owner, item::NewItem { item_type: item::ItemType::Insumo, ..base_new_item("Farinha", un) })
        .await
        .unwrap();
    let bread = item::create(&pool, &owner, item::NewItem { item_type: item::ItemType::Fabricado, ..base_new_item("Pão", un) })
        .await
        .unwrap();
    item::set_active(&pool, &owner, &bread.id, false).await.unwrap();

    let result = recipe::create(
        &pool,
        recipe::NewRecipe {
            item_id: bread.id.clone(),
            yield_qty: dec!(1),
            yield_unit_id: un,
            components: vec![recipe::NewComponent {
                component_item_id: flour.id.clone(),
                quantity: dec!(1),
                unit_id: un,
                loss_percent: dec!(0),
            }],
        },
    )
    .await;

    assert!(matches!(
        result,
        Err(DomainError::InactiveItemInRecipe { item_id }) if item_id == bread.id
    ));
}
