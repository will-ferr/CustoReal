use rust_decimal::Decimal;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::auth::{Action, Role};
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
            other => Err(DomainError::InvalidEnum {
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
/// stock tracking AND have an actual threshold configured: min_stock_qty
/// defaults to 0, and a brand-new item with zero stock and no threshold set
/// is not "low on stock", it's simply not configured yet.
///
/// Filtering happens in Rust via `Decimal` rather than `CAST(... AS REAL)`
/// in SQL, consistent with the rest of the codebase's "no floats near
/// money/quantities" rule — the item catalog of a small business is small
/// enough that fetching active, stock-tracked items and filtering in
/// memory is not a performance concern.
pub async fn list_low_stock(pool: &SqlitePool) -> DomainResult<Vec<Item>> {
    let rows = sqlx::query_as::<_, ItemRow>(
        r#"
        SELECT id, sku, barcode, name, item_type, unit_id, track_stock,
               allow_negative_stock, min_stock_qty, current_stock_qty,
               average_cost, last_purchase_cost, sale_price, active
        FROM items
        WHERE active = 1 AND track_stock = 1
        ORDER BY name
        "#,
    )
    .fetch_all(pool)
    .await?;

    let items: Vec<Item> = rows.into_iter().map(Item::try_from).collect::<DomainResult<_>>()?;

    Ok(items
        .into_iter()
        .filter(|item| item.min_stock_qty > Decimal::ZERO && item.current_stock_qty <= item.min_stock_qty)
        .collect())
}

/// Manually sets an item's practiced sale price to something other than
/// what the pricing engine recommends. Restricted to Dono/Gerente — this is
/// exactly the kind of "critical alteration" the business asked to have
/// audited, so every call writes an `audit_log` row with the old and new
/// price alongside the reason given.
pub async fn override_price(
    pool: &SqlitePool,
    acting_role: Role,
    item_id: &str,
    new_price: Decimal,
    reason: &str,
    created_by: Option<&str>,
) -> DomainResult<()> {
    acting_role.require(Action::OverridePrice)?;

    if new_price < Decimal::ZERO {
        return Err(DomainError::NegativeValue {
            field: "sale_price",
            value: new_price,
        });
    }
    if reason.trim().is_empty() {
        return Err(DomainError::RequiredField { field: "reason" });
    }

    let mut tx = pool.begin().await?;

    let old_price_raw: Option<String> =
        sqlx::query_scalar("SELECT sale_price FROM items WHERE id = ?")
            .bind(item_id)
            .fetch_optional(&mut *tx)
            .await?;
    let old_price_raw = old_price_raw.ok_or_else(|| DomainError::ItemNotFound {
        item_id: item_id.to_string(),
    })?;
    let old_price = parse_decimal("sale_price", &old_price_raw)?;

    sqlx::query("UPDATE items SET sale_price = ? WHERE id = ?")
        .bind(to_text(new_price))
        .bind(item_id)
        .execute(&mut *tx)
        .await?;

    let audit_id = Uuid::new_v4().to_string();
    let old_value = serde_json::json!({ "sale_price": to_text(old_price) }).to_string();
    let new_value = serde_json::json!({ "sale_price": to_text(new_price), "reason": reason }).to_string();

    sqlx::query(
        r#"
        INSERT INTO audit_log (id, user_id, action, entity_type, entity_id, old_value_json, new_value_json)
        VALUES (?, ?, 'price_override', 'item', ?, ?, ?)
        "#,
    )
    .bind(audit_id)
    .bind(created_by)
    .bind(item_id)
    .bind(old_value)
    .bind(new_value)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}
