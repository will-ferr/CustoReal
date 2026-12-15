//! Integration tests for the item catalog CRUD added for the cadastros
//! screen: list_all, update_basic_info, set_active, and duplicate sku/
//! barcode detection.

use custoreal_domain::models::{item, unit};
use custoreal_domain::{db, DomainError};
use rust_decimal_macros::dec;

async fn unit_id(pool: &sqlx::SqlitePool, code: &str) -> i64 {
    unit::find_by_code(pool, code).await.unwrap().unwrap().id
}

#[tokio::test]
async fn create_rejects_a_duplicate_sku_with_a_clean_error() {
    let pool = db::connect_in_memory().await.unwrap();
    let un = unit_id(&pool, "UN").await;

    item::create(
        &pool,
        item::NewItem {
            sku: Some("SKU-1".to_string()),
            barcode: None,
            name: "Produto A".to_string(),
            item_type: item::ItemType::Revenda,
            unit_id: un,
            track_stock: true,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap();

    let result = item::create(
        &pool,
        item::NewItem {
            sku: Some("SKU-1".to_string()),
            barcode: None,
            name: "Produto B".to_string(),
            item_type: item::ItemType::Revenda,
            unit_id: un,
            track_stock: true,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await;

    assert!(matches!(
        result,
        Err(DomainError::DuplicateValue { field: "sku", .. })
    ));
}

#[tokio::test]
async fn create_rejects_a_duplicate_barcode_with_a_clean_error() {
    let pool = db::connect_in_memory().await.unwrap();
    let un = unit_id(&pool, "UN").await;

    item::create(
        &pool,
        item::NewItem {
            sku: None,
            barcode: Some("7891234567890".to_string()),
            name: "Produto A".to_string(),
            item_type: item::ItemType::Revenda,
            unit_id: un,
            track_stock: true,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap();

    let result = item::create(
        &pool,
        item::NewItem {
            sku: None,
            barcode: Some("7891234567890".to_string()),
            name: "Produto B".to_string(),
            item_type: item::ItemType::Revenda,
            unit_id: un,
            track_stock: true,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await;

    assert!(matches!(
        result,
        Err(DomainError::DuplicateValue {
            field: "código de barras",
            ..
        })
    ));
}

#[tokio::test]
async fn list_all_filters_by_item_type() {
    let pool = db::connect_in_memory().await.unwrap();
    let un = unit_id(&pool, "UN").await;

    for (name, item_type) in [
        ("Refrigerante", item::ItemType::Revenda),
        ("Farinha", item::ItemType::Insumo),
        ("X-Burger", item::ItemType::Fabricado),
    ] {
        item::create(
            &pool,
            item::NewItem {
                sku: None,
                barcode: None,
                name: name.to_string(),
                item_type,
                unit_id: un,
                track_stock: true,
                allow_negative_stock: false,
                min_stock_qty: dec!(0),
            },
        )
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
    let un = unit_id(&pool, "UN").await;

    let created = item::create(
        &pool,
        item::NewItem {
            sku: None,
            barcode: None,
            name: "Nome Original".to_string(),
            item_type: item::ItemType::Revenda,
            unit_id: un,
            track_stock: true,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap();

    item::update_basic_info(
        &pool,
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
}

#[tokio::test]
async fn update_basic_info_on_a_missing_item_fails_clearly() {
    let pool = db::connect_in_memory().await.unwrap();

    let result = item::update_basic_info(
        &pool,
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
async fn set_active_toggles_the_flag() {
    let pool = db::connect_in_memory().await.unwrap();
    let un = unit_id(&pool, "UN").await;

    let created = item::create(
        &pool,
        item::NewItem {
            sku: None,
            barcode: None,
            name: "Item".to_string(),
            item_type: item::ItemType::Revenda,
            unit_id: un,
            track_stock: true,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap();
    assert!(created.active);

    item::set_active(&pool, &created.id, false).await.unwrap();
    let deactivated = item::find_by_id(&pool, &created.id).await.unwrap().unwrap();
    assert!(!deactivated.active);

    item::set_active(&pool, &created.id, true).await.unwrap();
    let reactivated = item::find_by_id(&pool, &created.id).await.unwrap().unwrap();
    assert!(reactivated.active);
}
