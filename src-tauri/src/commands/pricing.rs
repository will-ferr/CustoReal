use chrono::NaiveDate;
use custoreal_domain::models::item;
use custoreal_domain::models::{fixed_cost, payment_method, pricing_params};
use custoreal_domain::{pricing, DomainError};
use tauri::State;

use crate::dto::{parse_money, FixedCostDto, PaymentMethodDto, PriceCalculationDto, PricingParametersDto};
use crate::error::{require_session, AppError, AppResult};
use crate::state::AppState;

const DATE_FORMAT: &str = "%Y-%m-%d";

fn parse_date(field_label: &str, raw: &str) -> AppResult<NaiveDate> {
    NaiveDate::parse_from_str(raw, DATE_FORMAT)
        .map_err(|_| AppError::Validation(format!("{field_label} inválida: '{raw}'")))
}

#[tauri::command]
pub async fn list_payment_methods(state: State<'_, AppState>) -> AppResult<Vec<PaymentMethodDto>> {
    require_session(&state).await?;

    let methods = payment_method::list_all(&state.pool).await?;
    Ok(methods.iter().map(PaymentMethodDto::from).collect())
}

#[tauri::command]
pub async fn list_fixed_costs(state: State<'_, AppState>) -> AppResult<Vec<FixedCostDto>> {
    let actor = require_session(&state).await?;

    let costs = fixed_cost::list_all(&state.pool, &actor).await?;
    Ok(costs.iter().map(FixedCostDto::from).collect())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewFixedCostPayload {
    pub name: String,
    pub category: String,
    pub monthly_amount: String,
    pub effective_from: String,
}

#[tauri::command]
pub async fn create_fixed_cost(
    state: State<'_, AppState>,
    payload: NewFixedCostPayload,
) -> AppResult<()> {
    let actor = require_session(&state).await?;

    let category = fixed_cost::FixedCostCategory::parse(&payload.category)
        .map_err(|_| AppError::Validation("categoria inválida".to_string()))?;
    let monthly_amount = parse_money("valor mensal", &payload.monthly_amount)?;
    let effective_from = parse_date("data de início", &payload.effective_from)?;

    fixed_cost::create(
        &state.pool,
        &actor,
        fixed_cost::NewFixedCost {
            name: payload.name,
            category,
            monthly_amount,
            effective_from,
        },
    )
    .await?;

    Ok(())
}

#[tauri::command]
pub async fn set_fixed_cost_active(
    state: State<'_, AppState>,
    fixed_cost_id: String,
    active: bool,
) -> AppResult<()> {
    let actor = require_session(&state).await?;
    fixed_cost::set_active(&state.pool, &actor, &fixed_cost_id, active).await?;
    Ok(())
}

/// `None` means "not configured yet" (a fresh install, before anyone has
/// ever saved pricing parameters) rather than an error — the settings
/// screen shows an empty form in that case instead of an error banner.
#[tauri::command]
pub async fn get_pricing_parameters(
    state: State<'_, AppState>,
) -> AppResult<Option<PricingParametersDto>> {
    let actor = require_session(&state).await?;

    match pricing_params::find_active(&state.pool, &actor).await {
        Ok(params) => Ok(Some(PricingParametersDto::from(&params))),
        Err(DomainError::NoActivePricingParameters) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetPricingParametersPayload {
    pub tax_percent: String,
    pub default_loss_percent: String,
    pub target_margin_percent: String,
    pub estimated_monthly_sales_qty: String,
    pub default_payment_method_id: Option<i64>,
    pub effective_from: String,
}

#[tauri::command]
pub async fn set_pricing_parameters(
    state: State<'_, AppState>,
    payload: SetPricingParametersPayload,
) -> AppResult<()> {
    let actor = require_session(&state).await?;

    let tax_percent = parse_money("imposto", &payload.tax_percent)?;
    let default_loss_percent = parse_money("perda/quebra padrão", &payload.default_loss_percent)?;
    let target_margin_percent = parse_money("margem alvo", &payload.target_margin_percent)?;
    let estimated_monthly_sales_qty =
        parse_money("volume estimado de vendas", &payload.estimated_monthly_sales_qty)?;
    let effective_from = parse_date("data de início", &payload.effective_from)?;

    pricing_params::set_active(
        &state.pool,
        &actor,
        pricing_params::NewPricingParameters {
            tax_percent,
            default_loss_percent,
            target_margin_percent,
            estimated_monthly_sales_qty,
            default_payment_method_id: payload.default_payment_method_id,
            effective_from,
        },
        chrono::Local::now().date_naive(),
    )
    .await?;

    Ok(())
}

/// Always calculates against today's date — there is no scenario in this
/// screen where the user picks a different reference date, so the command
/// doesn't accept one. Uses the machine's local date, not UTC: this is a
/// desktop app running wherever its till physically is, and a fixed
/// cost's `effective_from`/`effective_to` is set against the owner's own
/// calendar date. In Brazil (UTC-3), using UTC would flip to "tomorrow"
/// for the last three hours of every day, pulling a not-yet-effective
/// cost into today's allocation or dropping one that should still count.
#[tauri::command]
pub async fn calculate_price(state: State<'_, AppState>, item_id: String) -> AppResult<PriceCalculationDto> {
    let actor = require_session(&state).await?;

    let reference_date = chrono::Local::now().date_naive();
    let result = pricing::calculate_and_record(&state.pool, &actor, &item_id, reference_date).await?;
    Ok(PriceCalculationDto::from(result))
}

#[tauri::command]
pub async fn override_item_price(
    state: State<'_, AppState>,
    item_id: String,
    new_price: String,
    reason: String,
) -> AppResult<()> {
    let actor = require_session(&state).await?;
    let new_price = parse_money("preço", &new_price)?;

    item::override_price(&state.pool, &actor, &item_id, new_price, &reason).await?;

    Ok(())
}
