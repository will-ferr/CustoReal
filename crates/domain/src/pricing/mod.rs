pub mod engine;

use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::auth::{Action, AuthenticatedUser};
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
    /// `None` when the item has no practiced price yet — `items.sale_price`
    /// defaults to `0`, which is not a real price to simulate a margin
    /// against, so the recommendation is still computed but nothing is
    /// compared to it.
    pub real_margin_percent: Option<Decimal>,
    /// Non-fatal issues worth surfacing alongside the numbers — e.g. a cost
    /// of zero because the item (or one of its recipe's ingredients) has
    /// never actually been purchased yet, which silently understates the
    /// recommended price rather than erroring out.
    pub warnings: Vec<String>,
}

struct ComponentCostDetail {
    component_item_id: String,
    quantity: Decimal,
    loss_percent: Decimal,
    unit_cost: Decimal,
}

/// Direct unit cost plus everything about *how* it was derived — which
/// recipe (if any) and which component costs were used — so the caller can
/// write a snapshot that actually explains the number later.
struct CostingDetail {
    direct_unit_cost: Decimal,
    recipe_id: Option<String>,
    component_costs: Vec<ComponentCostDetail>,
    warnings: Vec<String>,
}

async fn cost_target_item(pool: &SqlitePool, target: &item::Item) -> DomainResult<CostingDetail> {
    match target.item_type {
        ItemType::Fabricado => {
            let recipe = recipe::find_by_item_id(pool, &target.id)
                .await?
                .ok_or_else(|| DomainError::RecipeNotFound {
                    item_id: target.id.clone(),
                })?;
            recipe.ensure_valid_yield()?;

            let mut engine_components = Vec::with_capacity(recipe.components.len());
            let mut component_costs = Vec::with_capacity(recipe.components.len());
            let mut warnings = Vec::new();

            for component in &recipe.components {
                let component_item = item::find_by_id(pool, &component.component_item_id)
                    .await?
                    .ok_or_else(|| DomainError::ItemNotFound {
                        item_id: component.component_item_id.clone(),
                    })?;

                if component_item.average_cost.is_zero() {
                    warnings.push(format!(
                        "insumo '{}' nunca foi comprado (custo médio zero) — o custo da receita está subestimado",
                        component_item.name
                    ));
                }

                engine_components.push(RecipeComponentCost {
                    quantity: component.quantity,
                    loss_percent: component.loss_percent,
                    unit_cost: component_item.average_cost,
                });
                component_costs.push(ComponentCostDetail {
                    component_item_id: component.component_item_id.clone(),
                    quantity: component.quantity,
                    loss_percent: component.loss_percent,
                    unit_cost: component_item.average_cost,
                });
            }

            let direct_unit_cost = engine::recipe_direct_unit_cost(recipe.yield_qty, &engine_components)?;

            Ok(CostingDetail {
                direct_unit_cost,
                recipe_id: Some(recipe.id),
                component_costs,
                warnings,
            })
        }
        ItemType::Insumo | ItemType::Revenda => {
            let mut warnings = Vec::new();
            if target.average_cost.is_zero() {
                warnings.push(format!(
                    "item '{}' nunca foi comprado (custo médio zero) — o preço recomendado está subestimado",
                    target.name
                ));
            }
            Ok(CostingDetail {
                direct_unit_cost: target.average_cost,
                recipe_id: None,
                component_costs: Vec::new(),
                warnings,
            })
        }
    }
}

/// Computes the recommended price for `item_id` from whatever fixed costs
/// and pricing parameters are currently active, persists the calculation to
/// `price_calculations` for audit/history, and returns the breakdown along
/// with how the currently practiced price compares. Restricted to whoever
/// can [`Action::ViewFinancialReports`] — see that check below for why.
///
/// Note on consistency: the reads below (parameters, fixed costs, item,
/// recipe, component costs) are not wrapped in a single transaction, so a
/// concurrent purchase could in principle change an average cost mid-
/// calculation. For a single-desktop, single-writer-at-a-time SQLite setup,
/// recording a merely-informational calculation (not a financial
/// transaction) with a cost that is a few milliseconds stale is an
/// acceptable Phase 1 trade-off against the complexity of threading a
/// shared transaction through every model-layer read function.
pub async fn calculate_and_record(
    pool: &SqlitePool,
    actor: &AuthenticatedUser,
    item_id: &str,
    reference_date: NaiveDate,
) -> DomainResult<RecommendedPriceResult> {
    // The result exposes direct cost, fixed-cost allocation, and realized
    // margin — exactly the cost/margin data Caixa/Estoque are kept out of
    // everywhere else. Gating here (rather than only at the Tauri command)
    // means no future caller can reach this without the check either.
    actor.role().require(Action::ViewFinancialReports)?;

    let target_item = item::find_by_id(pool, item_id)
        .await?
        .ok_or_else(|| DomainError::ItemNotFound {
            item_id: item_id.to_string(),
        })?;

    let params = pricing_params::find_active(pool, actor).await?;
    let total_fixed_costs = fixed_cost::sum_active_monthly_total(pool, reference_date).await?;
    let fixed_cost_allocated =
        engine::fixed_cost_per_unit(total_fixed_costs, params.estimated_monthly_sales_qty)?;

    let payment_fee_percent = match params.default_payment_method_id {
        Some(id) => payment_method::fee_percent(pool, id).await?,
        None => Decimal::ZERO,
    };

    let costing = cost_target_item(pool, &target_item).await?;

    let inputs = PriceInputs {
        direct_unit_cost: costing.direct_unit_cost,
        fixed_cost_allocated,
        loss_percent: params.default_loss_percent,
        tax_percent: params.tax_percent,
        payment_fee_percent,
        target_margin_percent: params.target_margin_percent,
    };

    let breakdown = engine::recommended_price(&inputs)?;

    let real_margin_percent = if target_item.sale_price > Decimal::ZERO {
        let simulation = engine::simulate_margin(
            target_item.sale_price,
            costing.direct_unit_cost,
            params.default_loss_percent,
            fixed_cost_allocated,
            params.tax_percent,
            payment_fee_percent,
        )?;
        Some(simulation.real_margin_percent)
    } else {
        None
    };

    let params_snapshot = serde_json::json!({
        "pricing_parameters_id": params.id,
        "reference_date": reference_date.format("%Y-%m-%d").to_string(),
        "estimated_monthly_sales_qty": to_text(params.estimated_monthly_sales_qty),
        "total_fixed_costs": to_text(total_fixed_costs),
        "payment_method_id": params.default_payment_method_id,
        "payment_fee_percent": to_text(payment_fee_percent),
        "loss_percent": to_text(params.default_loss_percent),
        "tax_percent": to_text(params.tax_percent),
        "target_margin_percent": to_text(params.target_margin_percent),
        "recipe_id": costing.recipe_id,
        "recipe_components": costing.component_costs.iter().map(|c| serde_json::json!({
            "component_item_id": c.component_item_id,
            "quantity": to_text(c.quantity),
            "loss_percent": to_text(c.loss_percent),
            "unit_cost": to_text(c.unit_cost),
        })).collect::<Vec<_>>(),
    })
    .to_string();

    persist_calculation(
        pool,
        item_id,
        &breakdown,
        &inputs,
        target_item.sale_price,
        real_margin_percent,
        params_snapshot,
    )
    .await?;

    Ok(RecommendedPriceResult {
        direct_unit_cost: breakdown.direct_unit_cost,
        loss_cost: breakdown.loss_cost,
        fixed_cost_allocated: breakdown.fixed_cost_allocated,
        recommended_price: breakdown.recommended_price,
        practiced_price: target_item.sale_price,
        real_margin_percent,
        warnings: costing.warnings,
    })
}

#[allow(clippy::too_many_arguments)]
async fn persist_calculation(
    pool: &SqlitePool,
    item_id: &str,
    breakdown: &engine::PriceBreakdown,
    inputs: &PriceInputs,
    practiced_price: Decimal,
    real_margin_percent: Option<Decimal>,
    params_snapshot_json: String,
) -> DomainResult<()> {
    let id = Uuid::new_v4().to_string();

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
    .bind(real_margin_percent.map(to_text))
    .bind(params_snapshot_json)
    .execute(pool)
    .await?;

    Ok(())
}
