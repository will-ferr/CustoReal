use rust_decimal::Decimal;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::error::{DomainError, DomainResult};
use crate::money::{parse_decimal, to_text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemType {
    /// Raw-material ingredient, consumed by a recipe (ficha técnica).
    Insumo,
    /// Resale product sold as-is (grocery/mercearia).
    Revenda,
    /// Manufactured item, sold through its own recipe (lanchonete/bar dish).
    Fabricado,
}

impl ItemType {
    fn as_str(self) -> &'static str {
        match self {
            ItemType::Insumo => "insumo",
            ItemType::Revenda => "revenda",
            ItemType::Fabricado => "fabricado",
        }
    }

    fn parse(raw: &str) -> DomainResult<Self> {
        match raw {
            "insumo" => Ok(ItemType::Insumo),
            "revenda" => Ok(ItemType::Revenda),
            "fabricado" => Ok(ItemType::Fabricado),
            other => Err(DomainError::InvalidDecimal {
                field: "item_type",
                raw: other.to_string(),
            }),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub id: String,
    pub sku: Option<String>,
    pub barcode: Option<String>,
    pub name: String,
    pub item_type: ItemType,
    pub unit_id: i64,
    pub track_stock: bool,
    pub allow_negative_stock: bool,
    pub min_stock_qty: Decimal,
    pub current_stock_qty: Decimal,
    pub average_cost: Decimal,
    pub last_purchase_cost: Decimal,
    pub sale_price: Decimal,
    pub active: bool,
}

/// Raw row shape as it comes out of SQLite — every numeric/enum column is
/// still TEXT here; `TryFrom` below is the single place that parses it.
#[derive(sqlx::FromRow)]
struct ItemRow {
    id: String,
    sku: Option<String>,
    barcode: Option<String>,
    name: String,
    item_type: String,
    unit_id: i64,
    track_stock: bool,
    allow_negative_stock: bool,
    min_stock_qty: String,
    current_stock_qty: String,
    average_cost: String,
    last_purchase_cost: String,
    sale_price: String,
    active: bool,
}

impl TryFrom<ItemRow> for Item {
    type Error = DomainError;

    fn try_from(row: ItemRow) -> DomainResult<Self> {
        Ok(Item {
            id: row.id,
            sku: row.sku,
            barcode: row.barcode,
            name: row.name,
            item_type: ItemType::parse(&row.item_type)?,
            unit_id: row.unit_id,
            track_stock: row.track_stock,
            allow_negative_stock: row.allow_negative_stock,
            min_stock_qty: parse_decimal("min_stock_qty", &row.min_stock_qty)?,
            current_stock_qty: parse_decimal("current_stock_qty", &row.current_stock_qty)?,
            average_cost: parse_decimal("average_cost", &row.average_cost)?,
            last_purchase_cost: parse_decimal("last_purchase_cost", &row.last_purchase_cost)?,
            sale_price: parse_decimal("sale_price", &row.sale_price)?,
            active: row.active,
        })
    }
}

pub struct NewItem {
    pub sku: Option<String>,
    pub barcode: Option<String>,
    pub name: String,
    pub item_type: ItemType,
    pub unit_id: i64,
    pub track_stock: bool,
    pub allow_negative_stock: bool,
    pub min_stock_qty: Decimal,
}

pub async fn create(pool: &SqlitePool, new_item: NewItem) -> DomainResult<Item> {
    let id = Uuid::new_v4().to_string();

    sqlx::query(
        r#"
        INSERT INTO items (
            id, sku, barcode, name, item_type, unit_id,
            track_stock, allow_negative_stock, min_stock_qty
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(&id)
    .bind(&new_item.sku)
    .bind(&new_item.barcode)
    .bind(&new_item.name)
    .bind(new_item.item_type.as_str())
    .bind(new_item.unit_id)
    .bind(new_item.track_stock)
    .bind(new_item.allow_negative_stock)
    .bind(to_text(new_item.min_stock_qty))
    .execute(pool)
    .await?;

    find_by_id(pool, &id)
        .await?
        .ok_or(DomainError::ItemNotFound { item_id: id })
}

pub async fn find_by_id(pool: &SqlitePool, item_id: &str) -> DomainResult<Option<Item>> {
    let row = sqlx::query_as::<_, ItemRow>(
        r#"
        SELECT id, sku, barcode, name, item_type, unit_id, track_stock,
               allow_negative_stock, min_stock_qty, current_stock_qty,
               average_cost, last_purchase_cost, sale_price, active
        FROM items WHERE id = ?
        "#,
    )
    .bind(item_id)
    .fetch_optional(pool)
    .await?;

    row.map(Item::try_from).transpose()
}

pub async fn find_by_barcode(pool: &SqlitePool, barcode: &str) -> DomainResult<Option<Item>> {
    let row = sqlx::query_as::<_, ItemRow>(
        r#"
        SELECT id, sku, barcode, name, item_type, unit_id, track_stock,
               allow_negative_stock, min_stock_qty, current_stock_qty,
               average_cost, last_purchase_cost, sale_price, active
        FROM items WHERE barcode = ? AND active = 1
        "#,
    )
    .bind(barcode)
    .fetch_optional(pool)
    .await?;

    row.map(Item::try_from).transpose()
}

/// Items whose cached stock balance is at or below their minimum threshold —
/// drives the low-stock alert list. Only evaluated for items that opted into
/// stock tracking.
pub async fn list_low_stock(pool: &SqlitePool) -> DomainResult<Vec<Item>> {
    let rows = sqlx::query_as::<_, ItemRow>(
        r#"
        SELECT id, sku, barcode, name, item_type, unit_id, track_stock,
               allow_negative_stock, min_stock_qty, current_stock_qty,
               average_cost, last_purchase_cost, sale_price, active
        FROM items
        WHERE active = 1
          AND track_stock = 1
          AND CAST(current_stock_qty AS REAL) <= CAST(min_stock_qty AS REAL)
        ORDER BY name
        "#,
    )
    .fetch_all(pool)
    .await?;

    rows.into_iter().map(Item::try_from).collect()
}
