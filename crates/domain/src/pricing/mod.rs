pub mod engine;

use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::error::{DomainError, DomainResult};
use crate::models::item::{self, ItemType};
use crate::models::{fixed_cost, payment_method, pricing_params, recipe};
use crate::money::to_text;
use engine::{PriceInputs, RecipeComponentCost};

pub struct RecommendedPriceResult {
    pub direct_unit_cost: Decimal,
    pub loss_cost: Decimal,
    pub fixed_cost_allocated: Decimal,
    pub recommended_price: Decimal,
    pub practiced_price: Decimal,
    pub real_margin_percent: Decimal,
}

/// Computes the direct unit cost of `item_id`: its own average purchase
/// cost for `insumo`/`revenda` items, or the recipe-derived cost for a
/// `fabricado` item (each ingredient's current average cost, run through
/// [`engine::recipe_direct_unit_cost`]).
async fn direct_unit_cost(pool: &SqlitePool, target: &item::Item) -> DomainResult<Decimal> {
    match target.item_type {
        ItemType::Fabricado => {
            let recipe = recipe::find_by_item_id(pool, &target.id)
                .await?
                .ok_or_else(|| DomainError::RecipeNotFound {
                    item_id: target.id.clone(),
                })?;
            recipe.ensure_valid_yield()?;

            let mut component_costs = Vec::with_capacity(recipe.components.len());
            for component in &recipe.components {
                let component_item = item::find_by_id(pool, &component.component_item_id)
                    .await?
                    .ok_or_else(|| DomainError::ItemNotFound {
                        item_id: component.component_item_id.clone(),
                    })?;
                component_costs.push(RecipeComponentCost {
                    quantity: component.quantity,
                    loss_percent: component.loss_percent,
                    unit_cost: component_item.average_cost,
                });
            }

            engine::recipe_direct_unit_cost(recipe.yield_qty, &component_costs)
        }
        ItemType::Insumo | ItemType::Revenda => Ok(target.average_cost),
    }
}

/// Computes the recommended price for `item_id` from whatever fixed costs
/// and pricing parameters are currently active, persists the calculation to
/// `price_calculations` for audit/history, and returns the breakdown along
/// with how the currently practiced price compares.
pub async fn calculate_and_record(
    pool: &SqlitePool,
    item_id: &str,
    reference_date: NaiveDate,
) -> DomainResult<RecommendedPriceResult> {
    let target_item = item::find_by_id(pool, item_id)
        .await?
        .ok_or_else(|| DomainError::ItemNotFound {
            item_id: item_id.to_string(),
        })?;

    let params = pricing_params::find_active(pool).await?;
    let total_fixed_costs = fixed_cost::sum_active_monthly_total(pool, reference_date).await?;
    let fixed_cost_allocated =
        engine::fixed_cost_per_unit(total_fixed_costs, params.estimated_monthly_sales_qty)?;

    let payment_fee_percent = match params.default_payment_method_id {
        Some(id) => payment_method::fee_percent(pool, id).await?,
        None => Decimal::ZERO,
    };

    let cost = direct_unit_cost(pool, &target_item).await?;

    let inputs = PriceInputs {
        direct_unit_cost: cost,
        fixed_cost_allocated,
        loss_percent: params.default_loss_percent,
        tax_percent: params.tax_percent,
        payment_fee_percent,
        target_margin_percent: params.target_margin_percent,
    };

    let breakdown = engine::recommended_price(&inputs)?;

    let margin_simulation = engine::simulate_margin(
        target_item.sale_price,
        cost,
        params.default_loss_percent,
        fixed_cost_allocated,
        params.tax_percent,
        payment_fee_percent,
    )?;

    persist_calculation(pool, item_id, &inputs, &breakdown, target_item.sale_price, margin_simulation.real_margin_percent)
        .await?;

    Ok(RecommendedPriceResult {
        direct_unit_cost: breakdown.direct_unit_cost,
        loss_cost: breakdown.loss_cost,
        fixed_cost_allocated: breakdown.fixed_cost_allocated,
        recommended_price: breakdown.recommended_price,
        practiced_price: target_item.sale_price,
        real_margin_percent: margin_simulation.real_margin_percent,
    })
}

async fn persist_calculation(
    pool: &SqlitePool,
    item_id: &str,
    inputs: &PriceInputs,
    breakdown: &engine::PriceBreakdown,
    practiced_price: Decimal,
    real_margin_percent: Decimal,
) -> DomainResult<()> {
    let id = Uuid::new_v4().to_string();
    let params_snapshot = serde_json::json!({
        "loss_percent": to_text(inputs.loss_percent),
        "tax_percent": to_text(inputs.tax_percent),
        "payment_fee_percent": to_text(inputs.payment_fee_percent),
        "target_margin_percent": to_text(inputs.target_margin_percent),
    })
    .to_string();

    sqlx::query(
        r#"
        INSERT INTO price_calculations (
            id, item_id, direct_unit_cost, fixed_cost_allocated, loss_cost,
            tax_percent, payment_fee_percent, target_margin_percent,
            recommended_price, practiced_price, real_margin_percent, params_snapshot_json
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(id)
    .bind(item_id)
    .bind(to_text(breakdown.direct_unit_cost))
    .bind(to_text(breakdown.fixed_cost_allocated))
    .bind(to_text(breakdown.loss_cost))
    .bind(to_text(inputs.tax_percent))
    .bind(to_text(inputs.payment_fee_percent))
    .bind(to_text(inputs.target_margin_percent))
    .bind(to_text(breakdown.recommended_price))
    .bind(to_text(practiced_price))
    .bind(to_text(real_margin_percent))
    .bind(params_snapshot)
    .execute(pool)
    .await?;

    Ok(())
}
