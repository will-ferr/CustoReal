use chrono::NaiveDate;
use custoreal_domain::models::item;
use custoreal_domain::stock;
use tauri::State;

use crate::dto::{parse_money, ItemDto, ItemLotDto, StockMovementDto};
use crate::error::{require_session, AppError, AppResult};
use crate::state::AppState;

const DATE_FORMAT: &str = "%Y-%m-%d";

fn parse_date(field_label: &str, raw: &str) -> AppResult<NaiveDate> {
    NaiveDate::parse_from_str(raw, DATE_FORMAT)
        .map_err(|_| AppError::Validation(format!("{field_label} inválida: '{raw}'")))
}

#[tauri::command]
pub async fn list_low_stock_items(state: State<'_, AppState>) -> AppResult<Vec<ItemDto>> {
    let actor = require_session(&state).await?;

    let items = item::list_low_stock(&state.pool).await?;
    Ok(items.iter().map(|item| ItemDto::for_actor(item, &actor)).collect())
}

/// `expiry_date`/`lot_code` arrive as empty strings from a form left blank,
/// not `null` — same "blank means not set" rule as `items.rs`'s `non_empty`.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceivePurchasePayload {
    pub item_id: String,
    pub quantity: String,
    pub unit_cost: String,
    pub lot_code: Option<String>,
    pub expiry_date: Option<String>,
    pub note: Option<String>,
}

#[tauri::command]
pub async fn receive_purchase(
    state: State<'_, AppState>,
    payload: ReceivePurchasePayload,
) -> AppResult<()> {
    let actor = require_session(&state).await?;

    let quantity = parse_money("quantidade", &payload.quantity)?;
    let unit_cost = parse_money("custo unitário", &payload.unit_cost)?;
    let expiry_date = payload
        .expiry_date
        .filter(|v| !v.trim().is_empty())
        .map(|raw| parse_date("validade", &raw))
        .transpose()?;

    stock::receive_purchase(
        &state.pool,
        stock::PurchaseEntryRequest {
            item_id: payload.item_id,
            quantity,
            unit_cost,
            lot_code: payload.lot_code.filter(|v| !v.trim().is_empty()),
            expiry_date,
            created_by: Some(actor.id().to_string()),
            note: payload.note.filter(|v| !v.trim().is_empty()),
        },
        chrono::Local::now().date_naive(),
    )
    .await?;

    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdjustInventoryPayload {
    pub item_id: String,
    pub new_quantity: String,
    pub reason: String,
}

#[tauri::command]
pub async fn adjust_inventory(
    state: State<'_, AppState>,
    payload: AdjustInventoryPayload,
) -> AppResult<()> {
    let actor = require_session(&state).await?;

    let new_quantity = parse_money("quantidade", &payload.new_quantity)?;

    stock::adjust_inventory(
        &state.pool,
        &actor,
        stock::AdjustmentRequest {
            item_id: payload.item_id,
            new_quantity,
            reason: payload.reason,
        },
    )
    .await?;

    Ok(())
}

#[tauri::command]
pub async fn list_stock_movements(
    state: State<'_, AppState>,
    item_id: String,
) -> AppResult<Vec<StockMovementDto>> {
    let actor = require_session(&state).await?;

    let movements = stock::list_movements(&state.pool, &item_id, 50).await?;
    Ok(movements.iter().map(|m| StockMovementDto::for_actor(m, &actor)).collect())
}

#[tauri::command]
pub async fn list_open_lots(state: State<'_, AppState>, item_id: String) -> AppResult<Vec<ItemLotDto>> {
    let actor = require_session(&state).await?;

    let lots = stock::list_open_lots(&state.pool, &item_id).await?;
    Ok(lots.iter().map(|lot| ItemLotDto::for_actor(lot, &actor)).collect())
}
