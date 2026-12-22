use custoreal_domain::models::{item, unit};
use tauri::State;

use crate::dto::{parse_money, ItemDto, UnitDto};
use crate::error::{require_session, AppError, AppResult};
use crate::state::AppState;

#[tauri::command]
pub async fn list_units(state: State<'_, AppState>) -> AppResult<Vec<UnitDto>> {
    require_session(&state).await?;

    let units = unit::list_all(&state.pool).await?;
    Ok(units.iter().map(UnitDto::from).collect())
}

fn parse_item_type_filter(item_type: Option<String>) -> AppResult<Option<item::ItemType>> {
    item_type
        .map(|raw| {
            item::ItemType::parse(&raw)
                .map_err(|_| AppError::Validation("tipo de item inválido".to_string()))
        })
        .transpose()
}

/// Used by the frente de venda screen's barcode entry — a scanner is just a
/// fast way to type digits followed by Enter, so this is the same lookup a
/// manual barcode field would need.
#[tauri::command]
pub async fn find_item_by_barcode(
    state: State<'_, AppState>,
    barcode: String,
) -> AppResult<Option<ItemDto>> {
    let actor = require_session(&state).await?;

    let found = item::find_by_barcode(&state.pool, &barcode).await?;
    Ok(found.map(|item| ItemDto::for_actor(&item, &actor)))
}

#[tauri::command]
pub async fn list_items(
    state: State<'_, AppState>,
    item_type: Option<String>,
) -> AppResult<Vec<ItemDto>> {
    let actor = require_session(&state).await?;

    let filter = parse_item_type_filter(item_type)?;
    let items = item::list_all(&state.pool, filter).await?;
    Ok(items.iter().map(|item| ItemDto::for_actor(item, &actor)).collect())
}

/// Request shape for creating an item. `min_stock_qty` arrives as the
/// string the user typed (or left as the form's "0" default) — see
/// `dto::parse_money` for why that's parsed here rather than trusting a
/// JSON number.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewItemPayload {
    pub sku: Option<String>,
    pub barcode: Option<String>,
    pub name: String,
    pub item_type: String,
    pub unit_id: i64,
    pub track_stock: bool,
    pub allow_negative_stock: bool,
    pub min_stock_qty: String,
}

#[tauri::command]
pub async fn create_item(state: State<'_, AppState>, payload: NewItemPayload) -> AppResult<ItemDto> {
    let actor = require_session(&state).await?;

    let item_type = item::ItemType::parse(&payload.item_type)
        .map_err(|_| AppError::Validation("tipo de item inválido".to_string()))?;
    let min_stock_qty = parse_money("estoque mínimo", &payload.min_stock_qty)?;

    let created = item::create(
        &state.pool,
        &actor,
        item::NewItem {
            sku: non_empty(payload.sku),
            barcode: non_empty(payload.barcode),
            name: payload.name,
            item_type,
            unit_id: payload.unit_id,
            track_stock: payload.track_stock,
            allow_negative_stock: payload.allow_negative_stock,
            min_stock_qty,
        },
    )
    .await?;

    Ok(ItemDto::for_actor(&created, &actor))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateItemPayload {
    pub name: String,
    pub sku: Option<String>,
    pub barcode: Option<String>,
    pub min_stock_qty: String,
    pub track_stock: bool,
    pub allow_negative_stock: bool,
}

#[tauri::command]
pub async fn update_item(
    state: State<'_, AppState>,
    item_id: String,
    payload: UpdateItemPayload,
) -> AppResult<()> {
    let actor = require_session(&state).await?;

    let min_stock_qty = parse_money("estoque mínimo", &payload.min_stock_qty)?;

    item::update_basic_info(
        &state.pool,
        &actor,
        &item_id,
        item::ItemUpdate {
            name: payload.name,
            sku: non_empty(payload.sku),
            barcode: non_empty(payload.barcode),
            min_stock_qty,
            track_stock: payload.track_stock,
            allow_negative_stock: payload.allow_negative_stock,
        },
    )
    .await?;

    Ok(())
}

#[tauri::command]
pub async fn set_item_active(
    state: State<'_, AppState>,
    item_id: String,
    active: bool,
) -> AppResult<()> {
    let actor = require_session(&state).await?;
    item::set_active(&state.pool, &actor, &item_id, active).await?;
    Ok(())
}

/// A blank string from a text input means "not set" for an optional field
/// like sku/barcode, not a literal empty string stored in the database —
/// otherwise every item created without one would collide as duplicates of
/// `""` the moment a second one tried it.
fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}
