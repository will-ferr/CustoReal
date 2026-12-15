//! Atomic stock movements. Every write here opens a transaction with
//! `BEGIN IMMEDIATE` via `pool.begin_with(...)`, which makes SQLite grab the
//! write lock up front (instead of the default deferred mode, where two
//! writers could both start and race to upgrade their lock) — this is what
//! makes a decrement under concurrent sales safe: whoever opens the second
//! transaction simply waits (up to the busy_timeout set in `db::connect`)
//! until the first one finishes, so the balance check and the write are
//! never torn apart by another writer.
//!
//! Using `sqlx::Transaction` (rather than hand-rolled `BEGIN`/`COMMIT` over
//! a raw connection) also means that if a caller's future is ever dropped
//! before `commit()` runs — a cancelled request, a timeout — the `Drop`
//! impl issues the `ROLLBACK` for us and the connection goes back to the
//! pool clean, instead of returning to the pool mid-transaction and wedging
//! every later write behind a lock nobody will ever release.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::{Sqlite, SqlitePool, Transaction};
use uuid::Uuid;

use crate::auth::{Action, Role};
use crate::error::{DomainError, DomainResult};
use crate::money::{parse_decimal, to_text};

const DATE_FORMAT: &str = "%Y-%m-%d";

pub struct PurchaseEntryRequest {
    pub item_id: String,
    pub quantity: Decimal,
    pub unit_cost: Decimal,
    pub lot_code: Option<String>,
    pub expiry_date: Option<NaiveDate>,
    pub created_by: Option<String>,
    pub note: Option<String>,
}

pub struct SaleRequest {
    pub item_id: String,
    pub quantity: Decimal,
    pub reference_type: String,
    pub reference_id: String,
    pub created_by: Option<String>,
}

pub struct AdjustmentRequest {
    pub item_id: String,
    pub new_quantity: Decimal,
    pub reason: String,
    pub created_by: Option<String>,
    /// Manually overriding a stock count (rather than moving it through a
    /// purchase or a sale) is exactly the kind of correction the business
    /// wants restricted to Dono/Gerente — enforced before anything else in
    /// [`adjust_inventory`].
    pub acting_role: Role,
}

async fn begin(pool: &SqlitePool) -> DomainResult<Transaction<'static, Sqlite>> {
    Ok(pool.begin_with("BEGIN IMMEDIATE").await?)
}

/// Registers a purchase/goods-receipt entry: optionally opens a new stock
/// lot, recomputes the item's weighted average cost, and appends a ledger
/// movement — all atomically.
pub async fn receive_purchase(pool: &SqlitePool, req: PurchaseEntryRequest) -> DomainResult<()> {
    if req.quantity <= Decimal::ZERO {
        return Err(DomainError::NonPositiveQuantity { value: req.quantity });
    }
    if req.unit_cost < Decimal::ZERO {
        return Err(DomainError::NegativeValue {
            field: "unit_cost",
            value: req.unit_cost,
        });
    }

    let mut tx = begin(pool).await?;
    receive_purchase_tx(&mut tx, &req).await?;
    tx.commit().await?;
    Ok(())
}

async fn receive_purchase_tx(
    tx: &mut Transaction<'static, Sqlite>,
    req: &PurchaseEntryRequest,
) -> DomainResult<()> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT current_stock_qty, average_cost FROM items WHERE id = ?")
            .bind(&req.item_id)
            .fetch_optional(&mut **tx)
            .await?;

    let (current_raw, avg_raw) = row.ok_or_else(|| DomainError::ItemNotFound {
        item_id: req.item_id.clone(),
    })?;

    let current_qty = parse_decimal("current_stock_qty", &current_raw)?;
    let current_avg = parse_decimal("average_cost", &avg_raw)?;

    // An item that was pushed negative by a prior sale (allow_negative_stock)
    // contributes nothing to the cost basis of incoming stock — only the
    // physical quantity actually on hand does.
    let current_qty_for_costing = current_qty.max(Decimal::ZERO);
    let new_qty = current_qty + req.quantity;
    let costing_basis = current_qty_for_costing + req.quantity;
    let new_avg = if costing_basis.is_zero() {
        current_avg
    } else {
        ((current_qty_for_costing * current_avg) + (req.quantity * req.unit_cost)) / costing_basis
    }
    .round_dp(4);

    let mut lot_id = None;
    if req.lot_code.is_some() || req.expiry_date.is_some() {
        let id = Uuid::new_v4().to_string();
        sqlx::query(
            r#"
            INSERT INTO item_lots (id, item_id, lot_code, expiry_date, quantity, unit_cost)
            VALUES (?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(&req.item_id)
        .bind(&req.lot_code)
        .bind(req.expiry_date.map(|d| d.format(DATE_FORMAT).to_string()))
        .bind(to_text(req.quantity))
        .bind(to_text(req.unit_cost))
        .execute(&mut **tx)
        .await?;
        lot_id = Some(id);
    }

    sqlx::query("UPDATE items SET current_stock_qty = ?, average_cost = ?, last_purchase_cost = ? WHERE id = ?")
        .bind(to_text(new_qty))
        .bind(to_text(new_avg))
        .bind(to_text(req.unit_cost))
        .bind(&req.item_id)
        .execute(&mut **tx)
        .await?;

    insert_movement(
        tx,
        &req.item_id,
        lot_id.as_deref(),
        "entrada_compra",
        req.quantity,
        req.unit_cost,
        Some("purchase"),
        None,
        req.note.as_deref(),
        req.created_by.as_deref(),
    )
    .await
}

/// Sells `quantity` units of an item. For a `fabricado` item this does not
/// touch the item's own stock (it is made to order) — it decomposes the sale
/// through the active recipe and decrements each ingredient instead.
pub async fn sell_item(pool: &SqlitePool, req: SaleRequest) -> DomainResult<()> {
    if req.quantity <= Decimal::ZERO {
        return Err(DomainError::NonPositiveQuantity { value: req.quantity });
    }

    let mut tx = begin(pool).await?;
    sell_item_tx(&mut tx, &req).await?;
    tx.commit().await?;
    Ok(())
}

async fn sell_item_tx(tx: &mut Transaction<'static, Sqlite>, req: &SaleRequest) -> DomainResult<()> {
    let item_type: Option<String> = sqlx::query_scalar("SELECT item_type FROM items WHERE id = ?")
        .bind(&req.item_id)
        .fetch_optional(&mut **tx)
        .await?;

    let item_type = item_type.ok_or_else(|| DomainError::ItemNotFound {
        item_id: req.item_id.clone(),
    })?;

    if item_type == "fabricado" {
        consume_recipe_components(tx, req).await
    } else {
        decrement_item_stock(
            tx,
            &req.item_id,
            req.quantity,
            "saida_venda",
            Some(req.reference_type.as_str()),
            Some(&req.reference_id),
            req.created_by.as_deref(),
            None,
        )
        .await
    }
}

async fn consume_recipe_components(
    tx: &mut Transaction<'static, Sqlite>,
    req: &SaleRequest,
) -> DomainResult<()> {
    let recipe: Option<(String, String)> =
        sqlx::query_as("SELECT id, yield_qty FROM recipes WHERE item_id = ? AND active = 1")
            .bind(&req.item_id)
            .fetch_optional(&mut **tx)
            .await?;

    let (recipe_id, yield_qty_raw) = recipe.ok_or_else(|| DomainError::RecipeNotFound {
        item_id: req.item_id.clone(),
    })?;

    let yield_qty = parse_decimal("recipe.yield_qty", &yield_qty_raw)?;
    if yield_qty <= Decimal::ZERO {
        return Err(DomainError::NonPositiveQuantity { value: yield_qty });
    }

    let components: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT component_item_id, quantity, loss_percent FROM recipe_components WHERE recipe_id = ?",
    )
    .bind(&recipe_id)
    .fetch_all(&mut **tx)
    .await?;

    let batches_sold = req.quantity / yield_qty;
    // Carries which manufactured item this consumption was produced for,
    // since the ledger row belongs to the ingredient, not the dish.
    let note = format!("produção de {} (ficha técnica {})", req.item_id, recipe_id);

    for (component_item_id, qty_raw, loss_raw) in components {
        let component_qty = parse_decimal("recipe_component.quantity", &qty_raw)?;
        let loss_percent = parse_decimal("recipe_component.loss_percent", &loss_raw)?;

        if !(Decimal::ZERO..Decimal::ONE_HUNDRED).contains(&loss_percent) {
            return Err(DomainError::InvalidPercentage {
                field: "recipe_component.loss_percent",
                value: loss_percent,
            });
        }

        let loss_factor = Decimal::ONE - (loss_percent / Decimal::ONE_HUNDRED);
        let consumption = (component_qty * batches_sold) / loss_factor;

        decrement_item_stock(
            tx,
            &component_item_id,
            consumption,
            "producao_consumo",
            Some(req.reference_type.as_str()),
            Some(&req.reference_id),
            req.created_by.as_deref(),
            Some(note.as_str()),
        )
        .await?;
    }

    Ok(())
}

/// Shared by direct sales and recipe decomposition: validates there is
/// enough stock (unless the item explicitly allows going negative), applies
/// FEFO consumption across open lots, updates the cached balance, and
/// appends the ledger entry.
///
/// Items with `track_stock = 0` (e.g. a resale item the owner deliberately
/// does not want stock-controlled) are a deliberate no-op here: no balance
/// check, no ledger row — there is nothing to decrement.
#[allow(clippy::too_many_arguments)]
async fn decrement_item_stock(
    tx: &mut Transaction<'static, Sqlite>,
    item_id: &str,
    quantity: Decimal,
    movement_type: &str,
    reference_type: Option<&str>,
    reference_id: Option<&str>,
    created_by: Option<&str>,
    note: Option<&str>,
) -> DomainResult<()> {
    let row: Option<(String, bool, String, bool)> = sqlx::query_as(
        "SELECT current_stock_qty, allow_negative_stock, average_cost, track_stock FROM items WHERE id = ?",
    )
    .bind(item_id)
    .fetch_optional(&mut **tx)
    .await?;

    let (current_raw, allow_negative, avg_cost_raw, track_stock) =
        row.ok_or_else(|| DomainError::ItemNotFound {
            item_id: item_id.to_string(),
        })?;

    if !track_stock {
        return Ok(());
    }

    let current = parse_decimal("current_stock_qty", &current_raw)?;
    let avg_cost = parse_decimal("average_cost", &avg_cost_raw)?;
    let new_balance = current - quantity;

    if new_balance < Decimal::ZERO && !allow_negative {
        return Err(DomainError::InsufficientStock {
            item_id: item_id.to_string(),
            available: current,
            requested: quantity,
        });
    }

    sqlx::query("UPDATE items SET current_stock_qty = ? WHERE id = ?")
        .bind(to_text(new_balance))
        .bind(item_id)
        .execute(&mut **tx)
        .await?;

    consume_from_lots(tx, item_id, quantity).await?;

    insert_movement(
        tx,
        item_id,
        None,
        movement_type,
        quantity,
        avg_cost,
        reference_type,
        reference_id,
        note,
        created_by,
    )
    .await
}

/// Best-effort FEFO (first-expiry-first-out) bookkeeping across open lots.
/// Items that were never received through a lot (no `item_lots` rows) —
/// including every purchase entry made without a lot code/expiry date, and
/// every positive manual adjustment, neither of which open a lot — simply
/// have nothing to update here. Lot tracking is opt-in per item: the cached
/// `items.current_stock_qty` balance (validated above) is always the
/// authoritative figure; this function only keeps per-lot bookkeeping in
/// sync for items that use it, so FEFO ordering is only meaningful for
/// items received exclusively through lots.
async fn consume_from_lots(
    tx: &mut Transaction<'static, Sqlite>,
    item_id: &str,
    quantity: Decimal,
) -> DomainResult<()> {
    let lots: Vec<(String, String)> = sqlx::query_as(
        r#"
        SELECT id, quantity FROM item_lots
        WHERE item_id = ?
        ORDER BY (expiry_date IS NULL), expiry_date ASC, received_at ASC
        "#,
    )
    .bind(item_id)
    .fetch_all(&mut **tx)
    .await?;

    let mut remaining = quantity;
    for (lot_id, qty_raw) in lots {
        if remaining <= Decimal::ZERO {
            break;
        }
        let lot_qty = parse_decimal("item_lot.quantity", &qty_raw)?;
        if lot_qty <= Decimal::ZERO {
            continue;
        }
        let take = remaining.min(lot_qty);

        sqlx::query("UPDATE item_lots SET quantity = ? WHERE id = ?")
            .bind(to_text(lot_qty - take))
            .bind(&lot_id)
            .execute(&mut **tx)
            .await?;

        remaining -= take;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn insert_movement(
    tx: &mut Transaction<'static, Sqlite>,
    item_id: &str,
    lot_id: Option<&str>,
    movement_type: &str,
    quantity: Decimal,
    unit_cost: Decimal,
    reference_type: Option<&str>,
    reference_id: Option<&str>,
    note: Option<&str>,
    created_by: Option<&str>,
) -> DomainResult<()> {
    let movement_id = Uuid::new_v4().to_string();
    sqlx::query(
        r#"
        INSERT INTO stock_movements (
            id, item_id, lot_id, movement_type, quantity, unit_cost,
            reference_type, reference_id, note, created_by
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(movement_id)
    .bind(item_id)
    .bind(lot_id)
    .bind(movement_type)
    .bind(to_text(quantity))
    .bind(to_text(unit_cost))
    .bind(reference_type)
    .bind(reference_id)
    .bind(note)
    .bind(created_by)
    .execute(&mut **tx)
    .await?;

    Ok(())
}

/// Manually sets an item's stock to `new_quantity`, deriving the delta as a
/// ledger movement and always writing an audit_log row — manual stock
/// changes are exactly the kind of "critical alteration" that must stay
/// traceable to a user and a reason.
pub async fn adjust_inventory(pool: &SqlitePool, req: AdjustmentRequest) -> DomainResult<()> {
    req.acting_role.require(Action::AdjustStockManually)?;

    if req.reason.trim().is_empty() {
        return Err(DomainError::RequiredField { field: "reason" });
    }

    let mut tx = begin(pool).await?;
    adjust_inventory_tx(&mut tx, &req).await?;
    tx.commit().await?;
    Ok(())
}

async fn adjust_inventory_tx(
    tx: &mut Transaction<'static, Sqlite>,
    req: &AdjustmentRequest,
) -> DomainResult<()> {
    let row: Option<(String, bool, String)> = sqlx::query_as(
        "SELECT current_stock_qty, allow_negative_stock, average_cost FROM items WHERE id = ?",
    )
    .bind(&req.item_id)
    .fetch_optional(&mut **tx)
    .await?;

    let (current_raw, allow_negative, avg_cost_raw) = row.ok_or_else(|| DomainError::ItemNotFound {
        item_id: req.item_id.clone(),
    })?;
    let current = parse_decimal("current_stock_qty", &current_raw)?;
    let avg_cost = parse_decimal("average_cost", &avg_cost_raw)?;

    if req.new_quantity < Decimal::ZERO && !allow_negative {
        return Err(DomainError::NegativeValue {
            field: "new_quantity",
            value: req.new_quantity,
        });
    }

    let delta = req.new_quantity - current;
    if delta.is_zero() {
        return Ok(());
    }

    let (movement_type, movement_qty) = if delta > Decimal::ZERO {
        ("ajuste_positivo", delta)
    } else {
        ("ajuste_negativo", -delta)
    };

    sqlx::query("UPDATE items SET current_stock_qty = ? WHERE id = ?")
        .bind(to_text(req.new_quantity))
        .bind(&req.item_id)
        .execute(&mut **tx)
        .await?;

    if movement_type == "ajuste_negativo" {
        consume_from_lots(tx, &req.item_id, movement_qty).await?;
    }

    insert_movement(
        tx,
        &req.item_id,
        None,
        movement_type,
        movement_qty,
        avg_cost,
        Some("manual"),
        None,
        Some(req.reason.as_str()),
        req.created_by.as_deref(),
    )
    .await?;

    let audit_id = Uuid::new_v4().to_string();
    let old_value = serde_json::json!({ "current_stock_qty": to_text(current) }).to_string();
    let new_value = serde_json::json!({
        "current_stock_qty": to_text(req.new_quantity),
        "reason": req.reason,
    })
    .to_string();

    sqlx::query(
        r#"
        INSERT INTO audit_log (id, user_id, action, entity_type, entity_id, old_value_json, new_value_json)
        VALUES (?, ?, 'manual_stock_adjustment', 'item', ?, ?, ?)
        "#,
    )
    .bind(audit_id)
    .bind(&req.created_by)
    .bind(&req.item_id)
    .bind(old_value)
    .bind(new_value)
    .execute(&mut **tx)
    .await?;

    Ok(())
}
