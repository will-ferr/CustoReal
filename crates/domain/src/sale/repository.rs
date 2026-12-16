//! Point-of-sale checkout. A sale order and every line's stock decrement
//! are written in one `BEGIN IMMEDIATE` transaction — reusing
//! `stock::sell_item_tx` directly rather than calling the public
//! `stock::sell_item` once per line (which would each open and commit its
//! own transaction) — so a failure on one line (insufficient stock, an
//! inactive item) rolls back every line that ran before it, not just
//! itself. There is no "open" order state: a sale is created already
//! `finalizado` in one call, which is all a till needs — nothing here
//! holds a cart across multiple round-trips to the database.

use rust_decimal::{Decimal, RoundingStrategy};
use sqlx::SqlitePool;
use std::collections::HashMap;
use uuid::Uuid;

use crate::auth::{Action, AuthenticatedUser};
use crate::error::{DomainError, DomainResult};
use crate::money::{parse_decimal, to_text};
use crate::stock::{self, SaleRequest};

pub struct SaleLineRequest {
    pub item_id: String,
    pub quantity: Decimal,
}

pub struct NewSaleRequest {
    pub lines: Vec<SaleLineRequest>,
    pub payment_method_id: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct SaleReceiptLine {
    pub item_id: String,
    pub item_name: String,
    pub quantity: Decimal,
    pub unit_price: Decimal,
    pub total_price: Decimal,
}

#[derive(Debug, Clone)]
pub struct SaleReceipt {
    pub order_id: String,
    pub total_amount: Decimal,
    pub payment_method_id: Option<i64>,
    pub lines: Vec<SaleReceiptLine>,
}

/// Rings up a multi-line sale: resolves each line's unit price from the
/// item's own currently practiced `sale_price` (a cashier cannot type an
/// arbitrary price here — that's `item::override_price`, a separate,
/// audited, Dono/Gerente-only action), decrements stock for every line
/// (transparently decomposing a `fabricado` item through its recipe, same
/// as any other sale), and records the order.
///
/// Deliberately open to every role, like `stock::receive_purchase`/
/// `sell_item` — ringing up a sale is the operational floor action this
/// whole screen exists for, not a privileged one.
pub async fn finalize_sale(
    pool: &SqlitePool,
    actor: &AuthenticatedUser,
    req: NewSaleRequest,
) -> DomainResult<SaleReceipt> {
    if req.lines.is_empty() {
        return Err(DomainError::RequiredField { field: "itens" });
    }
    for line in &req.lines {
        if line.quantity <= Decimal::ZERO {
            return Err(DomainError::NonPositiveQuantity { value: line.quantity });
        }
    }

    let order_id = Uuid::new_v4().to_string();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    if let Some(payment_method_id) = req.payment_method_id {
        // Checked again here, inside the lock this transaction holds, not
        // just before it: validating against `pool` before BEGIN IMMEDIATE
        // would leave a window where someone deactivates the payment
        // method between that check and this transaction's commit, and
        // the sale would still record it. payment_method::fee_percent
        // can't be reused here — it takes `&SqlitePool`, not this open
        // transaction — so its existence+active check is inlined.
        let active: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM payment_methods WHERE id = ? AND active = 1")
                .bind(payment_method_id)
                .fetch_optional(&mut *tx)
                .await?;
        if active.is_none() {
            return Err(DomainError::PaymentMethodNotFound { payment_method_id });
        }
    }

    // Inserted before any line: sale_order_items.sale_order_id is a
    // foreign key against this row, so the parent must exist first.
    // total_amount is a placeholder, corrected by an UPDATE once every
    // line's price is known — the alternative (resolving every line's
    // price in a read-only pass before opening the transaction) would
    // read prices outside the lock this transaction holds.
    sqlx::query(
        r#"
        INSERT INTO sale_orders (id, status, payment_method_id, total_amount, opened_by, closed_at)
        VALUES (?, 'finalizado', ?, '0', ?, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
        "#,
    )
    .bind(&order_id)
    .bind(req.payment_method_id)
    .bind(actor.id())
    .execute(&mut *tx)
    .await?;

    let mut lines = Vec::with_capacity(req.lines.len());
    let mut total_amount = Decimal::ZERO;

    for line in &req.lines {
        let row: Option<(String, String, bool)> =
            sqlx::query_as("SELECT name, sale_price, active FROM items WHERE id = ?")
                .bind(&line.item_id)
                .fetch_optional(&mut *tx)
                .await?;
        let (item_name, sale_price_raw, active) =
            row.ok_or_else(|| DomainError::ItemNotFound { item_id: line.item_id.clone() })?;
        if !active {
            return Err(DomainError::InactiveItem { item_name });
        }

        let unit_price = parse_decimal("item.sale_price", &sale_price_raw)?;
        if unit_price <= Decimal::ZERO {
            return Err(DomainError::ItemWithoutPrice { item_name });
        }
        // Commercial rounding (nearest, ties away from zero) — not the
        // Decimal default (nearest, ties to even), which rounds an exact
        // tie toward whichever neighbor has an even last digit regardless
        // of direction: R$1 * 4.525kg is an exact tie between R$4.52 and
        // R$4.53, and ties-to-even would pick R$4.52 (the even one) where
        // a till/scale display rounds up to R$4.53. Also deliberately not
        // the cost-side "always toward positive infinity" convention used
        // elsewhere in this codebase, which would round every non-exact
        // value up and overcharge — this is what the customer is actually
        // charged, not an internal cost figure.
        let total_price =
            (unit_price * line.quantity).round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
        total_amount += total_price;

        stock::sell_item_tx(
            &mut tx,
            &SaleRequest {
                item_id: line.item_id.clone(),
                quantity: line.quantity,
                reference_type: "sale_order".to_string(),
                reference_id: order_id.clone(),
            },
            actor.id(),
        )
        .await?;

        let sale_item_id = Uuid::new_v4().to_string();
        sqlx::query(
            r#"
            INSERT INTO sale_order_items (id, sale_order_id, item_id, quantity, unit_price, total_price)
            VALUES (?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&sale_item_id)
        .bind(&order_id)
        .bind(&line.item_id)
        .bind(to_text(line.quantity))
        .bind(to_text(unit_price))
        .bind(to_text(total_price))
        .execute(&mut *tx)
        .await?;

        lines.push(SaleReceiptLine {
            item_id: line.item_id.clone(),
            item_name,
            quantity: line.quantity,
            unit_price,
            total_price,
        });
    }

    sqlx::query("UPDATE sale_orders SET total_amount = ? WHERE id = ?")
        .bind(to_text(total_amount))
        .bind(&order_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    Ok(SaleReceipt {
        order_id,
        total_amount,
        payment_method_id: req.payment_method_id,
        lines,
    })
}

/// Voids a sale that was already finalized, restoring the stock it
/// consumed. Reverses *exactly* what the sale changed — not by
/// recomputing the recipe again (which might have changed since) but by
/// reading back the sale's own `saida_venda`/`producao_consumo` ledger
/// rows (matched by `reference_type = 'sale_order'` and
/// `reference_id = <order_id>`) and crediting each item the same quantity
/// those rows actually debited. A cancelled order's lines are not
/// restored into the specific lots they were drawn from — the same
/// simplification `stock::adjust_inventory` already makes for a manual
/// correction — only the cached balance and the ledger.
pub async fn cancel_order(
    pool: &SqlitePool,
    actor: &AuthenticatedUser,
    order_id: &str,
    reason: &str,
) -> DomainResult<()> {
    actor.role().require(Action::CancelSale)?;

    if reason.trim().is_empty() {
        return Err(DomainError::RequiredField { field: "reason" });
    }

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let status: Option<String> = sqlx::query_scalar("SELECT status FROM sale_orders WHERE id = ?")
        .bind(order_id)
        .fetch_optional(&mut *tx)
        .await?;
    let status = status.ok_or_else(|| DomainError::SaleOrderNotFound { order_id: order_id.to_string() })?;
    if status != "finalizado" {
        return Err(DomainError::InvalidArgument {
            field: "status",
            reason: "só é possível cancelar uma venda finalizada",
        });
    }

    let movements: Vec<(String, String)> = sqlx::query_as(
        r#"
        SELECT item_id, quantity FROM stock_movements
        WHERE reference_type = 'sale_order' AND reference_id = ?
          AND movement_type IN ('saida_venda', 'producao_consumo')
        "#,
    )
    .bind(order_id)
    .fetch_all(&mut *tx)
    .await?;

    // A line can touch the same item more than once (e.g. two different
    // dishes on the order sharing an ingredient), so every debit against
    // an item is summed before crediting it back once.
    let mut to_restore: HashMap<String, Decimal> = HashMap::new();
    for (item_id, qty_raw) in movements {
        let qty = parse_decimal("stock_movement.quantity", &qty_raw)?;
        *to_restore.entry(item_id).or_insert(Decimal::ZERO) += qty;
    }

    for (item_id, quantity) in to_restore {
        let row: Option<(String, String)> =
            sqlx::query_as("SELECT current_stock_qty, average_cost FROM items WHERE id = ?")
                .bind(&item_id)
                .fetch_optional(&mut *tx)
                .await?;
        let (current_raw, avg_raw) = row.ok_or_else(|| DomainError::ItemNotFound { item_id: item_id.clone() })?;
        let current = parse_decimal("current_stock_qty", &current_raw)?;
        let avg_cost = parse_decimal("average_cost", &avg_raw)?;

        sqlx::query("UPDATE items SET current_stock_qty = ? WHERE id = ?")
            .bind(to_text(current + quantity))
            .bind(&item_id)
            .execute(&mut *tx)
            .await?;

        let movement_id = Uuid::new_v4().to_string();
        sqlx::query(
            r#"
            INSERT INTO stock_movements (
                id, item_id, movement_type, quantity, unit_cost,
                reference_type, reference_id, note, created_by
            ) VALUES (?, ?, 'ajuste_positivo', ?, ?, 'sale_cancel', ?, ?, ?)
            "#,
        )
        .bind(movement_id)
        .bind(&item_id)
        .bind(to_text(quantity))
        .bind(to_text(avg_cost))
        .bind(order_id)
        .bind(reason)
        .bind(actor.id())
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query("UPDATE sale_orders SET status = 'cancelado' WHERE id = ?")
        .bind(order_id)
        .execute(&mut *tx)
        .await?;

    let audit_id = Uuid::new_v4().to_string();
    let new_value = serde_json::json!({ "reason": reason }).to_string();
    sqlx::query(
        r#"
        INSERT INTO audit_log (id, user_id, action, entity_type, entity_id, new_value_json)
        VALUES (?, ?, 'sale_cancelled', 'sale_order', ?, ?)
        "#,
    )
    .bind(audit_id)
    .bind(actor.id())
    .bind(order_id)
    .bind(new_value)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct SaleOrderSummary {
    pub id: String,
    pub status: String,
    pub total_amount: Decimal,
    pub payment_method_name: Option<String>,
    pub opened_by_username: Option<String>,
    pub opened_at: String,
}

#[derive(sqlx::FromRow)]
struct SaleOrderSummaryRow {
    id: String,
    status: String,
    total_amount: String,
    payment_method_name: Option<String>,
    username: Option<String>,
    opened_at: String,
}

/// Recent orders, newest first — `total_amount` is the sale's own total,
/// not internal cost/margin data, so (like `Item.salePrice`) this is open
/// to every role; no `actor` parameter to check.
pub async fn list_recent(pool: &SqlitePool, limit: i64) -> DomainResult<Vec<SaleOrderSummary>> {
    let rows: Vec<SaleOrderSummaryRow> = sqlx::query_as(
        r#"
        SELECT o.id, o.status, o.total_amount, pm.name AS payment_method_name,
               u.username, o.opened_at
        FROM sale_orders o
        LEFT JOIN payment_methods pm ON pm.id = o.payment_method_id
        LEFT JOIN users u ON u.id = o.opened_by
        ORDER BY o.opened_at DESC, o.rowid DESC
        LIMIT ?
        "#,
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;

    rows.into_iter()
        .map(|row| {
            Ok(SaleOrderSummary {
                id: row.id,
                status: row.status,
                total_amount: parse_decimal("sale_order.total_amount", &row.total_amount)?,
                payment_method_name: row.payment_method_name,
                opened_by_username: row.username,
                opened_at: row.opened_at,
            })
        })
        .collect()
}
