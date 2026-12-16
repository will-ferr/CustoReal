use rust_decimal::Decimal;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::auth::{Action, AuthenticatedUser};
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
    pub fn as_str(self) -> &'static str {
        match self {
            ItemType::Insumo => "insumo",
            ItemType::Revenda => "revenda",
            ItemType::Fabricado => "fabricado",
        }
    }

    pub fn parse(raw: &str) -> DomainResult<Self> {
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

/// Maps a UNIQUE-constraint violation on `items.sku`/`items.barcode` to a
/// clean [`DomainError::DuplicateValue`] instead of a raw
/// [`DomainError::Database`] — the column name is recovered from the
/// driver's own error message (SQLite's wording always includes
/// `items.sku`/`items.barcode`), which is simpler than tracking which bind
/// parameter it was ourselves.
fn classify_unique_violation(
    error: sqlx::Error,
    sku: Option<&str>,
    barcode: Option<&str>,
) -> DomainError {
    if let sqlx::Error::Database(db_err) = &error {
        if db_err.is_unique_violation() {
            let message = db_err.message();
            if message.contains("items.sku") {
                if let Some(value) = sku {
                    return DomainError::DuplicateValue {
                        field: "sku",
                        value: value.to_string(),
                    };
                }
            }
            if message.contains("items.barcode") {
                if let Some(value) = barcode {
                    return DomainError::DuplicateValue {
                        field: "código de barras",
                        value: value.to_string(),
                    };
                }
            }
        }
    }
    error.into()
}

/// Pure check, no I/O: a quantity on a unit that doesn't allow fractions
/// (e.g. `UN`) must be a whole number — otherwise a min-stock threshold of
/// 2.5 units, or later a sale of 0.3 units, would be meaningless for
/// something only ever counted in whole pieces.
pub(crate) fn validate_quantity_fraction(
    value: Decimal,
    unit_code: &str,
    allows_fraction: bool,
) -> DomainResult<()> {
    if !allows_fraction && !value.fract().is_zero() {
        return Err(DomainError::FractionalQuantityNotAllowed {
            unit_code: unit_code.to_string(),
            value,
        });
    }
    Ok(())
}

pub async fn create(pool: &SqlitePool, actor: &AuthenticatedUser, new_item: NewItem) -> DomainResult<Item> {
    actor.role().require(Action::ManageCatalog)?;

    let name = new_item.name.trim().to_string();
    if name.is_empty() {
        return Err(DomainError::RequiredField { field: "name" });
    }
    if new_item.min_stock_qty < Decimal::ZERO {
        return Err(DomainError::NegativeValue {
            field: "min_stock_qty",
            value: new_item.min_stock_qty,
        });
    }

    // An unknown unit_id would otherwise only surface as a foreign-key
    // violation from the INSERT below — a raw DomainError::Database, logged
    // as an unexpected internal failure for what is really just bad input.
    let unit: Option<(String, bool)> =
        sqlx::query_as("SELECT code, allows_fraction FROM units_of_measure WHERE id = ?")
            .bind(new_item.unit_id)
            .fetch_optional(pool)
            .await?;
    let (unit_code, allows_fraction) = unit.ok_or(DomainError::InvalidArgument {
        field: "unit_id",
        reason: "unidade não encontrada",
    })?;
    validate_quantity_fraction(new_item.min_stock_qty, &unit_code, allows_fraction)?;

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
    .bind(&name)
    .bind(new_item.item_type.as_str())
    .bind(new_item.unit_id)
    .bind(new_item.track_stock)
    .bind(new_item.allow_negative_stock)
    .bind(to_text(new_item.min_stock_qty))
    .execute(pool)
    .await
    .map_err(|e| classify_unique_violation(e, new_item.sku.as_deref(), new_item.barcode.as_deref()))?;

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
    actor: &AuthenticatedUser,
    item_id: &str,
    new_price: Decimal,
    reason: &str,
) -> DomainResult<()> {
    actor.role().require(Action::OverridePrice)?;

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
    .bind(actor.id())
    .bind(item_id)
    .bind(old_value)
    .bind(new_value)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

/// Every item (active or not — a cadastro screen needs to show and
/// reactivate deactivated ones, not just hide them), optionally narrowed to
/// one [`ItemType`]. The catalog of a small business is small enough that
/// a plain unfiltered-by-default list with no pagination is fine.
pub async fn list_all(pool: &SqlitePool, item_type: Option<ItemType>) -> DomainResult<Vec<Item>> {
    let rows = match item_type {
        Some(item_type) => {
            sqlx::query_as::<_, ItemRow>(
                r#"
                SELECT id, sku, barcode, name, item_type, unit_id, track_stock,
                       allow_negative_stock, min_stock_qty, current_stock_qty,
                       average_cost, last_purchase_cost, sale_price, active
                FROM items WHERE item_type = ?
                ORDER BY name
                "#,
            )
            .bind(item_type.as_str())
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_as::<_, ItemRow>(
                r#"
                SELECT id, sku, barcode, name, item_type, unit_id, track_stock,
                       allow_negative_stock, min_stock_qty, current_stock_qty,
                       average_cost, last_purchase_cost, sale_price, active
                FROM items
                ORDER BY name
                "#,
            )
            .fetch_all(pool)
            .await?
        }
    };

    rows.into_iter().map(Item::try_from).collect()
}

/// The catalog fields a cadastro screen may freely edit. Deliberately
/// excludes `item_type` and `unit_id`: changing either on an item that
/// already has stock movements, a recipe, or recipe-component references
/// would silently invalidate cost history and quantity math recorded
/// against the unit it used to be in. Swapping those requires deactivating
/// this item and creating a new one instead.
pub struct ItemUpdate {
    pub name: String,
    pub sku: Option<String>,
    pub barcode: Option<String>,
    pub min_stock_qty: Decimal,
    pub track_stock: bool,
    pub allow_negative_stock: bool,
}

pub async fn update_basic_info(
    pool: &SqlitePool,
    actor: &AuthenticatedUser,
    item_id: &str,
    update: ItemUpdate,
) -> DomainResult<()> {
    actor.role().require(Action::ManageCatalog)?;

    let name = update.name.trim().to_string();
    if name.is_empty() {
        return Err(DomainError::RequiredField { field: "name" });
    }
    if update.min_stock_qty < Decimal::ZERO {
        return Err(DomainError::NegativeValue {
            field: "min_stock_qty",
            value: update.min_stock_qty,
        });
    }

    let mut tx = pool.begin().await?;

    let current: Option<(i64, bool, bool)> = sqlx::query_as(
        "SELECT unit_id, track_stock, allow_negative_stock FROM items WHERE id = ?",
    )
    .bind(item_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (unit_id, old_track_stock, old_allow_negative) =
        current.ok_or_else(|| DomainError::ItemNotFound {
            item_id: item_id.to_string(),
        })?;

    let unit: Option<(String, bool)> =
        sqlx::query_as("SELECT code, allows_fraction FROM units_of_measure WHERE id = ?")
            .bind(unit_id)
            .fetch_optional(&mut *tx)
            .await?;
    let (unit_code, allows_fraction) = unit.ok_or(DomainError::InvalidArgument {
        field: "unit_id",
        reason: "unidade não encontrada",
    })?;
    validate_quantity_fraction(update.min_stock_qty, &unit_code, allows_fraction)?;

    sqlx::query(
        r#"
        UPDATE items
        SET name = ?, sku = ?, barcode = ?, min_stock_qty = ?,
            track_stock = ?, allow_negative_stock = ?
        WHERE id = ?
        "#,
    )
    .bind(&name)
    .bind(&update.sku)
    .bind(&update.barcode)
    .bind(to_text(update.min_stock_qty))
    .bind(update.track_stock)
    .bind(update.allow_negative_stock)
    .bind(item_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| classify_unique_violation(e, update.sku.as_deref(), update.barcode.as_deref()))?;

    // track_stock/allow_negative_stock aren't just descriptive fields —
    // flipping either switches stock control off (or lets stock go
    // negative) for this item, which is exactly the kind of consequential
    // change the audit trail exists for.
    if update.track_stock != old_track_stock || update.allow_negative_stock != old_allow_negative {
        let audit_id = Uuid::new_v4().to_string();
        let old_value = serde_json::json!({
            "track_stock": old_track_stock,
            "allow_negative_stock": old_allow_negative,
        })
        .to_string();
        let new_value = serde_json::json!({
            "track_stock": update.track_stock,
            "allow_negative_stock": update.allow_negative_stock,
        })
        .to_string();

        sqlx::query(
            r#"
            INSERT INTO audit_log (id, user_id, action, entity_type, entity_id, old_value_json, new_value_json)
            VALUES (?, ?, 'item_stock_control_changed', 'item', ?, ?, ?)
            "#,
        )
        .bind(audit_id)
        .bind(actor.id())
        .bind(item_id)
        .bind(old_value)
        .bind(new_value)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(())
}

/// Deactivating (rather than deleting) is the only way to retire an item —
/// it may already be referenced by stock movements, a recipe, or past
/// sales, all of which would break or lose history if the row were
/// actually removed. Reactivating is the same call with `active: true`.
///
/// Deactivating an insumo still used by an active recipe is refused rather
/// than silently allowed: the next sale of whatever dish uses it would
/// consume stock of an item nobody can see or restock through the
/// catalog anymore.
pub async fn set_active(
    pool: &SqlitePool,
    actor: &AuthenticatedUser,
    item_id: &str,
    active: bool,
) -> DomainResult<()> {
    actor.role().require(Action::ManageCatalog)?;

    let mut tx = pool.begin().await?;

    if !active {
        // Names, not ids — an error a user has to act on ("desative a
        // ficha técnica de X primeiro") needs to say which dish, not a
        // UUID nobody looking at the screen can map back to anything.
        let used_by_name: Option<String> = sqlx::query_scalar(
            r#"
            SELECT i.name
            FROM recipe_components rc
            JOIN recipes r ON r.id = rc.recipe_id
            JOIN items i ON i.id = r.item_id
            WHERE rc.component_item_id = ? AND r.active = 1
            LIMIT 1
            "#,
        )
        .bind(item_id)
        .fetch_optional(&mut *tx)
        .await?;

        if let Some(used_by_name) = used_by_name {
            let item_name: Option<String> = sqlx::query_scalar("SELECT name FROM items WHERE id = ?")
                .bind(item_id)
                .fetch_optional(&mut *tx)
                .await?;
            let item_name = item_name.ok_or_else(|| DomainError::ItemNotFound {
                item_id: item_id.to_string(),
            })?;

            return Err(DomainError::ItemInUseByRecipe { item_name, used_by_name });
        }
    }

    let result = sqlx::query("UPDATE items SET active = ? WHERE id = ?")
        .bind(active)
        .bind(item_id)
        .execute(&mut *tx)
        .await?;

    if result.rows_affected() == 0 {
        return Err(DomainError::ItemNotFound {
            item_id: item_id.to_string(),
        });
    }

    let audit_id = Uuid::new_v4().to_string();
    let action_name = if active { "item_reactivated" } else { "item_deactivated" };
    sqlx::query(
        r#"
        INSERT INTO audit_log (id, user_id, action, entity_type, entity_id)
        VALUES (?, ?, ?, 'item', ?)
        "#,
    )
    .bind(audit_id)
    .bind(actor.id())
    .bind(action_name)
    .bind(item_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}
