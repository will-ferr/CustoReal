use custoreal_domain::sale;
use tauri::State;

use crate::dto::{parse_money, SaleOrderSummaryDto, SaleReceiptDto};
use crate::error::{require_session, AppResult};
use crate::state::AppState;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaleLinePayload {
    pub item_id: String,
    pub quantity: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSalePayload {
    pub lines: Vec<SaleLinePayload>,
    pub payment_method_id: Option<i64>,
}

#[tauri::command]
pub async fn finalize_sale(
    state: State<'_, AppState>,
    payload: NewSalePayload,
) -> AppResult<SaleReceiptDto> {
    let actor = require_session(&state).await?;

    let mut lines = Vec::with_capacity(payload.lines.len());
    for line in payload.lines {
        let quantity = parse_money("quantidade", &line.quantity)?;
        lines.push(sale::SaleLineRequest { item_id: line.item_id, quantity });
    }

    let receipt = sale::finalize_sale(
        &state.pool,
        &actor,
        sale::NewSaleRequest { lines, payment_method_id: payload.payment_method_id },
    )
    .await?;

    Ok(SaleReceiptDto::from(receipt))
}

#[tauri::command]
pub async fn cancel_sale(
    state: State<'_, AppState>,
    order_id: String,
    reason: String,
) -> AppResult<()> {
    let actor = require_session(&state).await?;
    sale::cancel_order(&state.pool, &actor, &order_id, &reason).await?;
    Ok(())
}

#[tauri::command]
pub async fn list_recent_sales(state: State<'_, AppState>) -> AppResult<Vec<SaleOrderSummaryDto>> {
    require_session(&state).await?;

    let orders = sale::list_recent(&state.pool, 50).await?;
    Ok(orders.iter().map(SaleOrderSummaryDto::from).collect())
}
