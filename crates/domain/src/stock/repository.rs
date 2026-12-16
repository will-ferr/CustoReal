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
use rust_decimal::{Decimal, RoundingStrategy};
use sqlx::{Sqlite, SqlitePool, Transaction};
use uuid::Uuid;

use crate::auth::{Action, AuthenticatedUser};
use crate::error::{DomainError, DomainResult};
use crate::models::item::validate_quantity_fraction;
use crate::money::{parse_decimal, to_text};

const DATE_FORMAT: &str = "%Y-%m-%d";

pub struct PurchaseEntryRequest {
    pub item_id: String,
    pub quantity: Decimal,
    pub unit_cost: Decimal,
    pub lot_code: Option<String>,
    pub expiry_date: Option<NaiveDate>,
    pub note: Option<String>,
}

pub struct SaleRequest {
    pub item_id: String,
    pub quantity: Decimal,
    pub reference_type: String,
    pub reference_id: String,
}

pub struct AdjustmentRequest {
    pub item_id: String,
    pub new_quantity: Decimal,
    pub reason: String,
}

async fn begin(pool: &SqlitePool) -> DomainResult<Transaction<'static, Sqlite>> {
    Ok(pool.begin_with("BEGIN IMMEDIATE").await?)
}

/// Registers a purchase/goods-receipt entry: optionally opens a new stock
/// lot, recomputes the item's weighted average cost, and appends a ledger
/// movement — all atomically.
///
/// Deliberately open to every role (see the doc comment on [`Action`] in
/// `auth::role` — purchase/sale flows any staff member performs aren't
/// gated): whoever receives the delivery is the one holding the invoice,
/// so an `Estoque` operator sees the unit cost regardless of whether they
/// can view cost *reports* elsewhere. Still takes `actor` (not an optional,
/// caller-supplied `created_by` string) so the ledger's audit trail can
/// never be forged or left blank by a future caller — only whoever actually
/// authenticated the call is recorded. `reference_date` is the caller's
/// notion of "today" (local date), used only to reject a lot `expiry_date`
/// already in the past — a receiving mistake worth catching immediately
/// rather than silently storing an already-expired lot.
pub async fn receive_purchase(
    pool: &SqlitePool,
    actor: &AuthenticatedUser,
    req: PurchaseEntryRequest,
    reference_date: NaiveDate,
) -> DomainResult<()> {
    if req.quantity <= Decimal::ZERO {
        return Err(DomainError::NonPositiveQuantity { value: req.quantity });
    }
    if req.unit_cost < Decimal::ZERO {
        return Err(DomainError::NegativeValue {
            field: "unit_cost",
            value: req.unit_cost,
        });
    }
    if let Some(expiry) = req.expiry_date {
        if expiry < reference_date {
            return Err(DomainError::InvalidArgument {
                field: "expiry_date",
                reason: "não pode ser uma data já vencida",
            });
        }
    }

    let mut tx = begin(pool).await?;
    receive_purchase_tx(&mut tx, &req, actor.id()).await?;
    tx.commit().await?;
    Ok(())
}

async fn receive_purchase_tx(
    tx: &mut Transaction<'static, Sqlite>,
    req: &PurchaseEntryRequest,
    actor_id: &str,
) -> DomainResult<()> {
    let row: Option<(String, String, String, bool)> = sqlx::query_as(
        r#"
        SELECT i.current_stock_qty, i.average_cost, u.code, u.allows_fraction
        FROM items i JOIN units_of_measure u ON u.id = i.unit_id
        WHERE i.id = ?
        "#,
    )
    .bind(&req.item_id)
    .fetch_optional(&mut **tx)
    .await?;

    let (current_raw, avg_raw, unit_code, allows_fraction) =
        row.ok_or_else(|| DomainError::ItemNotFound {
            item_id: req.item_id.clone(),
        })?;

    validate_quantity_fraction(req.quantity, &unit_code, allows_fraction)?;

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
        Some(actor_id),
    )
    .await
}

/// Sells `quantity` units of an item. For a `fabricado` item this does not
/// touch the item's own stock (it is made to order) — it decomposes the sale
/// through the active recipe and decrements each ingredient instead.
///
/// Deliberately open to every role, like [`receive_purchase`] — and, like
/// it, takes `actor` only for the ledger's `created_by` column, never a
/// caller-supplied id that could be forged or left blank.
pub async fn sell_item(pool: &SqlitePool, actor: &AuthenticatedUser, req: SaleRequest) -> DomainResult<()> {
    if req.quantity <= Decimal::ZERO {
        return Err(DomainError::NonPositiveQuantity { value: req.quantity });
    }

    let mut tx = begin(pool).await?;
    sell_item_tx(&mut tx, &req, actor.id()).await?;
    tx.commit().await?;
    Ok(())
}

/// `pub(crate)` rather than private: `sale::repository::finalize_sale`
/// needs to decrement several items inside one multi-line checkout's own
/// transaction — calling the public [`sell_item`] once per line would each
/// open and commit its own transaction, so a failure on line 3 could not
/// roll back lines 1 and 2.
pub(crate) async fn sell_item_tx(
    tx: &mut Transaction<'static, Sqlite>,
    req: &SaleRequest,
    actor_id: &str,
) -> DomainResult<()> {
    let row: Option<(String, String, bool)> = sqlx::query_as(
        r#"
        SELECT i.item_type, u.code, u.allows_fraction
        FROM items i JOIN units_of_measure u ON u.id = i.unit_id
        WHERE i.id = ?
        "#,
    )
    .bind(&req.item_id)
    .fetch_optional(&mut **tx)
    .await?;

    let (item_type, unit_code, allows_fraction) = row.ok_or_else(|| DomainError::ItemNotFound {
        item_id: req.item_id.clone(),
    })?;

    // The quantity being sold is always expressed in the item's own unit
    // (what the till/order actually recorded) — a fabricado dish still
    // sells in whole/fractional units of itself, regardless of how its
    // ingredients are measured, so this check applies either way.
    validate_quantity_fraction(req.quantity, &unit_code, allows_fraction)?;

    if item_type == "fabricado" {
        consume_recipe_components(tx, req, actor_id).await
    } else {
        decrement_item_stock(
            tx,
            &req.item_id,
            req.quantity,
            "saida_venda",
            Some(req.reference_type.as_str()),
            Some(&req.reference_id),
            Some(actor_id),
            None,
        )
        .await
    }
}

async fn consume_recipe_components(
    tx: &mut Transaction<'static, Sqlite>,
    req: &SaleRequest,
    actor_id: &str,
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
        // Dividing by a loss factor routinely produces a repeating decimal
        // (e.g. 1 / 0.9 = 1.111...); rounded up to 4 places, the same
        // direction and precision `pricing::engine` uses for every
        // loss-inflated cost figure — rounding consumption down would
        // quietly understate what a recipe actually used.
        let consumption = ((component_qty * batches_sold) / loss_factor)
            .round_dp_with_strategy(4, RoundingStrategy::ToPositiveInfinity);

        decrement_item_stock(
            tx,
            &component_item_id,
            consumption,
            "producao_consumo",
            Some(req.reference_type.as_str()),
            Some(&req.reference_id),
            Some(actor_id),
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

/// One row of an item's stock ledger, for display — the `unit_cost` here is
/// cost data like any other and callers must redact it for a role without
/// [`Action::ViewFinancialReports`], the same way `ItemDto::for_actor` does.
#[derive(Debug, Clone)]
pub struct StockMovement {
    pub id: String,
    pub movement_type: String,
    pub quantity: Decimal,
    pub unit_cost: Decimal,
    pub note: Option<String>,
    pub created_by_username: Option<String>,
    pub created_at: String,
}

#[derive(sqlx::FromRow)]
struct StockMovementRow {
    id: String,
    movement_type: String,
    quantity: String,
    unit_cost: String,
    note: Option<String>,
    username: Option<String>,
    created_at: String,
}

/// The most recent movements for one item, newest first — the ledger this
/// screen shows is a history, not a live balance (that's
/// `items.current_stock_qty`, already validated on every write above).
///
/// Orders by `created_at`, falling back to SQLite's implicit `rowid` only to
/// break a tie within the same millisecond (e.g. a recipe's components,
/// each decremented in turn) — `id` is a random UUID, so it can't break
/// that tie in insertion order the way `rowid` normally does. `rowid` alone
/// isn't reliable as the primary key here: this table has a `TEXT PRIMARY
/// KEY`, not an `INTEGER PRIMARY KEY`, and SQLite is free to renumber such
/// rowids on `VACUUM` (including the `VACUUM INTO` backups use).
pub async fn list_movements(
    pool: &SqlitePool,
    item_id: &str,
    limit: i64,
) -> DomainResult<Vec<StockMovement>> {
    let rows: Vec<StockMovementRow> = sqlx::query_as(
        r#"
        SELECT m.id, m.movement_type, m.quantity, m.unit_cost, m.note, u.username, m.created_at
        FROM stock_movements m
        LEFT JOIN users u ON u.id = m.created_by
        WHERE m.item_id = ?
        ORDER BY m.created_at DESC, m.rowid DESC
        LIMIT ?
        "#,
    )
    .bind(item_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    rows.into_iter()
        .map(|row| {
            Ok(StockMovement {
                id: row.id,
                movement_type: row.movement_type,
                quantity: parse_decimal("stock_movement.quantity", &row.quantity)?,
                unit_cost: parse_decimal("stock_movement.unit_cost", &row.unit_cost)?,
                note: row.note,
                created_by_username: row.username,
                created_at: row.created_at,
            })
        })
        .collect()
}

/// A still-open stock lot — same cost-redaction rule as [`StockMovement`].
#[derive(Debug, Clone)]
pub struct ItemLot {
    pub id: String,
    pub lot_code: Option<String>,
    pub expiry_date: Option<NaiveDate>,
    pub quantity: Decimal,
    pub unit_cost: Decimal,
}

#[derive(sqlx::FromRow)]
struct ItemLotRow {
    id: String,
    lot_code: Option<String>,
    expiry_date: Option<String>,
    quantity: String,
    unit_cost: String,
}

/// Lots with a positive remaining balance, FEFO order — the same ordering
/// `consume_from_lots` draws down in, so this is literally "what would be
/// consumed next, and when it expires." Filtered on the parsed `Decimal`,
/// not a float `CAST`, for the same reason `item::list_low_stock` is.
pub async fn list_open_lots(pool: &SqlitePool, item_id: &str) -> DomainResult<Vec<ItemLot>> {
    let rows: Vec<ItemLotRow> = sqlx::query_as(
        r#"
        SELECT id, lot_code, expiry_date, quantity, unit_cost
        FROM item_lots
        WHERE item_id = ?
        ORDER BY (expiry_date IS NULL), expiry_date ASC, received_at ASC
        "#,
    )
    .bind(item_id)
    .fetch_all(pool)
    .await?;

    rows.into_iter()
        .filter_map(|row| {
            let quantity = match parse_decimal("item_lot.quantity", &row.quantity) {
                Ok(q) => q,
                Err(err) => return Some(Err(err)),
            };
            if quantity <= Decimal::ZERO {
                return None;
            }
            let unit_cost = match parse_decimal("item_lot.unit_cost", &row.unit_cost) {
                Ok(c) => c,
                Err(err) => return Some(Err(err)),
            };
            let expiry_date = match row
                .expiry_date
                .map(|raw| {
                    NaiveDate::parse_from_str(&raw, DATE_FORMAT).map_err(|_| {
                        DomainError::InvalidStoredDate {
                            field: "item_lot.expiry_date",
                            raw: raw.clone(),
                        }
                    })
                })
                .transpose()
            {
                Ok(d) => d,
                Err(err) => return Some(Err(err)),
            };
            Some(Ok(ItemLot { id: row.id, lot_code: row.lot_code, expiry_date, quantity, unit_cost }))
        })
        .collect()
}

/// Manually sets an item's stock to `new_quantity`, deriving the delta as a
/// ledger movement and always writing an audit_log row — manual stock
/// changes are exactly the kind of "critical alteration" that must stay
/// traceable to a user and a reason.
pub async fn adjust_inventory(
    pool: &SqlitePool,
    actor: &AuthenticatedUser,
    req: AdjustmentRequest,
) -> DomainResult<()> {
    actor.role().require(Action::AdjustStockManually)?;

    if req.reason.trim().is_empty() {
        return Err(DomainError::RequiredField { field: "reason" });
    }

    let mut tx = begin(pool).await?;
    adjust_inventory_tx(&mut tx, actor, &req).await?;
    tx.commit().await?;
    Ok(())
}

async fn adjust_inventory_tx(
    tx: &mut Transaction<'static, Sqlite>,
    actor: &AuthenticatedUser,
    req: &AdjustmentRequest,
) -> DomainResult<()> {
    let row: Option<(String, bool, String, String, bool)> = sqlx::query_as(
        r#"
        SELECT i.current_stock_qty, i.allow_negative_stock, i.average_cost, u.code, u.allows_fraction
        FROM items i JOIN units_of_measure u ON u.id = i.unit_id
        WHERE i.id = ?
        "#,
    )
    .bind(&req.item_id)
    .fetch_optional(&mut **tx)
    .await?;

    let (current_raw, allow_negative, avg_cost_raw, unit_code, allows_fraction) =
        row.ok_or_else(|| DomainError::ItemNotFound {
            item_id: req.item_id.clone(),
        })?;
    let current = parse_decimal("current_stock_qty", &current_raw)?;
    let avg_cost = parse_decimal("average_cost", &avg_cost_raw)?;

    validate_quantity_fraction(req.new_quantity, &unit_code, allows_fraction)?;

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
        Some(actor.id()),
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
    .bind(actor.id())
    .bind(&req.item_id)
    .bind(old_value)
    .bind(new_value)
    .execute(&mut **tx)
    .await?;

    Ok(())
}
