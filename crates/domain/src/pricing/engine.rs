//! Pure pricing math — no database access, so every formula here is
//! directly unit-testable with plain `Decimal` values. `pricing::mod`
//! (the service layer) is what fetches rows and feeds them into these
//! functions.
//!
//! Rounding convention: every cost-side figure (fixed-cost allocation,
//! recipe cost, loss-inflated cost, the final recommended price) rounds
//! toward positive infinity, never to nearest. Rounding a *cost* down, or a
//! *price* down, both quietly erode the margin the caller asked for — e.g.
//! a price of 17.142857 recommended as 17.14 (nearest) undershoots the
//! target margin by a hair, every single sale. Rounding away from the
//! business is the only direction that is always safe. Figures that are
//! purely informational (the realized margin reported by
//! [`simulate_margin`] for a price someone is already charging) use plain
//! nearest-rounding instead, since there "safe direction" doesn't apply —
//! the number must just state the truth.

use rust_decimal::{Decimal, RoundingStrategy};

use crate::error::{DomainError, DomainResult};

/// Percentages that only ever get summed and checked against 100 as a
/// group (tax, payment fee, target margin) — an individual value over 100%
/// is still caught by that combined check, so only non-negativity matters
/// here.
fn require_percentage(field: &'static str, value: Decimal) -> DomainResult<()> {
    if value < Decimal::ZERO {
        return Err(DomainError::InvalidPercentage { field, value });
    }
    Ok(())
}

/// Percentages used as a loss/shrinkage divisor (`1 / (1 - p/100)`) must be
/// strictly less than 100 — at 100% the divisor is zero, and above 100% is
/// not a meaningful loss rate.
fn require_loss_percent(field: &'static str, value: Decimal) -> DomainResult<()> {
    if !(Decimal::ZERO..Decimal::ONE_HUNDRED).contains(&value) {
        return Err(DomainError::InvalidPercentage { field, value });
    }
    Ok(())
}

fn require_non_negative(field: &'static str, value: Decimal) -> DomainResult<()> {
    if value < Decimal::ZERO {
        return Err(DomainError::NegativeValue { field, value });
    }
    Ok(())
}

fn round_up(value: Decimal, dp: u32) -> Decimal {
    value.round_dp_with_strategy(dp, RoundingStrategy::ToPositiveInfinity)
}

/// Inflates a base quantity/cost by a loss/shrinkage percentage: if `p`
/// percent of input is lost, producing one usable unit of output requires
/// `1 / (1 - p/100)` units of input. This is the single loss formula used
/// everywhere in the engine — both a recipe ingredient's own prep loss and
/// a sale item's general shrinkage/breakage rate — so the two can never
/// drift into different conventions.
fn inflate_for_loss(base: Decimal, loss_percent: Decimal, field: &'static str) -> DomainResult<Decimal> {
    require_loss_percent(field, loss_percent)?;
    let retained_fraction = Decimal::ONE - (loss_percent / Decimal::ONE_HUNDRED);
    Ok(base / retained_fraction)
}

/// Monthly fixed costs divided by the estimated monthly sales volume: how
/// much of the rent/payroll/utilities bill each unit sold needs to carry.
pub fn fixed_cost_per_unit(
    total_fixed_costs: Decimal,
    estimated_monthly_sales_qty: Decimal,
) -> DomainResult<Decimal> {
    require_non_negative("total_fixed_costs", total_fixed_costs)?;
    if estimated_monthly_sales_qty <= Decimal::ZERO {
        return Err(DomainError::NonPositiveQuantity {
            value: estimated_monthly_sales_qty,
        });
    }
    Ok(round_up(total_fixed_costs / estimated_monthly_sales_qty, 4))
}

pub struct RecipeComponentCost {
    pub quantity: Decimal,
    /// Prep loss for this ingredient specifically (e.g. peeling,
    /// evaporation) — in `[0, 100)`.
    pub loss_percent: Decimal,
    pub unit_cost: Decimal,
}

/// Direct unit cost of a manufactured (`fabricado`) item: sum of each
/// ingredient's cost (inflated by its own prep-loss percentage) across one
/// production batch, divided by how many sellable units that batch yields.
pub fn recipe_direct_unit_cost(
    yield_qty: Decimal,
    components: &[RecipeComponentCost],
) -> DomainResult<Decimal> {
    if yield_qty <= Decimal::ZERO {
        return Err(DomainError::NonPositiveQuantity { value: yield_qty });
    }

    let mut batch_cost = Decimal::ZERO;
    for component in components {
        require_non_negative("recipe_component.quantity", component.quantity)?;
        require_non_negative("recipe_component.unit_cost", component.unit_cost)?;
        let raw_cost = component.quantity * component.unit_cost;
        batch_cost += inflate_for_loss(raw_cost, component.loss_percent, "recipe_component.loss_percent")?;
    }

    Ok(round_up(batch_cost / yield_qty, 4))
}

pub struct PriceInputs {
    pub direct_unit_cost: Decimal,
    pub fixed_cost_allocated: Decimal,
    /// General shrinkage/loss percentage (spoilage, breakage) applied on
    /// top of the direct cost via the same `inflate_for_loss` convention as
    /// a recipe component's own prep-loss percentage.
    pub loss_percent: Decimal,
    pub tax_percent: Decimal,
    pub payment_fee_percent: Decimal,
    pub target_margin_percent: Decimal,
}

#[derive(Debug, Clone, Copy)]
pub struct PriceBreakdown {
    pub direct_unit_cost: Decimal,
    pub loss_cost: Decimal,
    pub fixed_cost_allocated: Decimal,
    pub recommended_price: Decimal,
}

/// Solves for the recommended price algebraically instead of just adding a
/// markup on top of cost. Tax and payment fees are a percentage *of the
/// final price*, not of the cost — so naively doing
/// `price = cost * (1 + tax% + fee% + margin%)` systematically undercharges
/// (every one of those percentages ends up a smaller slice of revenue than
/// intended). The correct relation is:
///
/// ```text
/// price = cost_base + price * (tax% + fee% + margin%) / 100
/// price * (1 - (tax% + fee% + margin%) / 100) = cost_base
/// price = cost_base / (1 - (tax% + fee% + margin%) / 100)
/// ```
///
/// where `cost_base = direct_unit_cost_with_loss + fixed_cost_allocated`.
pub fn recommended_price(inputs: &PriceInputs) -> DomainResult<PriceBreakdown> {
    require_non_negative("direct_unit_cost", inputs.direct_unit_cost)?;
    require_non_negative("fixed_cost_allocated", inputs.fixed_cost_allocated)?;
    require_percentage("tax_percent", inputs.tax_percent)?;
    require_percentage("payment_fee_percent", inputs.payment_fee_percent)?;
    require_percentage("target_margin_percent", inputs.target_margin_percent)?;

    let cost_with_loss = inflate_for_loss(inputs.direct_unit_cost, inputs.loss_percent, "loss_percent")?;
    let loss_cost = round_up(cost_with_loss - inputs.direct_unit_cost, 4);
    let cost_base = inputs.direct_unit_cost + loss_cost + inputs.fixed_cost_allocated;

    let percent_of_price =
        inputs.tax_percent + inputs.payment_fee_percent + inputs.target_margin_percent;
    if percent_of_price >= Decimal::ONE_HUNDRED {
        return Err(DomainError::UnachievableMargin {
            total: percent_of_price,
        });
    }

    let divisor = Decimal::ONE - (percent_of_price / Decimal::ONE_HUNDRED);
    let recommended_price = round_up(cost_base / divisor, 2);

    Ok(PriceBreakdown {
        direct_unit_cost: inputs.direct_unit_cost,
        loss_cost,
        fixed_cost_allocated: inputs.fixed_cost_allocated,
        recommended_price,
    })
}

/// Break-even point in whole units: how many units must be sold per month
/// for `price`'s contribution margin (price minus its own variable cost) to
/// cover the total fixed cost bill. Always rounds up — selling the floor of
/// a fractional break-even point still leaves the fixed costs uncovered.
pub fn break_even_units(
    total_fixed_costs: Decimal,
    price: Decimal,
    variable_cost_per_unit: Decimal,
) -> DomainResult<Decimal> {
    require_non_negative("total_fixed_costs", total_fixed_costs)?;
    let contribution = price - variable_cost_per_unit;
    if contribution <= Decimal::ZERO {
        return Err(DomainError::NonPositiveContributionMargin {
            price,
            variable_cost: variable_cost_per_unit,
        });
    }
    Ok((total_fixed_costs / contribution).ceil())
}

#[derive(Debug, Clone, Copy)]
pub struct MarginSimulation {
    pub practiced_price: Decimal,
    pub direct_unit_cost: Decimal,
    pub loss_cost: Decimal,
    pub fixed_cost_allocated: Decimal,
    pub tax_cost: Decimal,
    pub payment_fee_cost: Decimal,
    pub total_cost: Decimal,
    pub real_margin_amount: Decimal,
    pub real_margin_percent: Decimal,
}

/// What margin a price that's actually being charged yields, given today's
/// costs and parameters — the "margem real vs. preço praticado" comparison
/// against [`recommended_price`]'s suggestion. Purely descriptive: rounds
/// to nearest, not up, because the goal here is to report reality, not to
/// stay on the safe side of a target.
pub fn simulate_margin(
    practiced_price: Decimal,
    direct_unit_cost: Decimal,
    loss_percent: Decimal,
    fixed_cost_allocated: Decimal,
    tax_percent: Decimal,
    payment_fee_percent: Decimal,
) -> DomainResult<MarginSimulation> {
    if practiced_price <= Decimal::ZERO {
        return Err(DomainError::NonPositiveQuantity {
            value: practiced_price,
        });
    }
    require_non_negative("direct_unit_cost", direct_unit_cost)?;
    require_non_negative("fixed_cost_allocated", fixed_cost_allocated)?;
    require_percentage("tax_percent", tax_percent)?;
    require_percentage("payment_fee_percent", payment_fee_percent)?;

    let cost_with_loss = inflate_for_loss(direct_unit_cost, loss_percent, "loss_percent")?;
    let loss_cost = (cost_with_loss - direct_unit_cost).round_dp(4);
    let tax_cost = (practiced_price * (tax_percent / Decimal::ONE_HUNDRED)).round_dp(4);
    let payment_fee_cost = (practiced_price * (payment_fee_percent / Decimal::ONE_HUNDRED)).round_dp(4);
    let total_cost = direct_unit_cost + loss_cost + fixed_cost_allocated + tax_cost + payment_fee_cost;
    let real_margin_amount = practiced_price - total_cost;
    let real_margin_percent = ((real_margin_amount / practiced_price) * Decimal::ONE_HUNDRED).round_dp(2);

    Ok(MarginSimulation {
        practiced_price,
        direct_unit_cost,
        loss_cost,
        fixed_cost_allocated,
        tax_cost,
        payment_fee_cost,
        total_cost,
        real_margin_amount,
        real_margin_percent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn fixed_cost_allocation_divides_evenly() {
        let per_unit = fixed_cost_per_unit(dec!(6000), dec!(1200)).unwrap();
        assert_eq!(per_unit, dec!(5.0000));
    }

    #[test]
    fn fixed_cost_allocation_rejects_zero_volume() {
        assert!(fixed_cost_per_unit(dec!(6000), dec!(0)).is_err());
    }

    #[test]
    fn recipe_cost_applies_prep_loss_and_divides_by_yield() {
        // 200 units of an ingredient costing 0.05/unit, 20% prep loss,
        // across a recipe that yields 4 sellable units.
        let components = vec![RecipeComponentCost {
            quantity: dec!(200),
            loss_percent: dec!(20),
            unit_cost: dec!(0.05),
        }];
        // batch_cost = (200 * 0.05) / (1 - 0.20) = 10 / 0.8 = 12.5
        // per unit = 12.5 / 4 = 3.125 -> rounded up to 4dp = 3.1250
        let cost = recipe_direct_unit_cost(dec!(4), &components).unwrap();
        assert_eq!(cost, dec!(3.1250));
    }

    #[test]
    fn recommended_price_matches_hand_computed_markup_over_price() {
        let inputs = PriceInputs {
            direct_unit_cost: dec!(10),
            fixed_cost_allocated: dec!(2),
            loss_percent: dec!(0),
            tax_percent: dec!(6),
            payment_fee_percent: dec!(4),
            target_margin_percent: dec!(20),
        };
        // cost_base = 12; divisor = 1 - 0.30 = 0.70; price = 12 / 0.7 = 17.142857...
        // rounded UP to cents -> 17.15, never 17.14 (which would undershoot).
        let breakdown = recommended_price(&inputs).unwrap();
        assert_eq!(breakdown.recommended_price, dec!(17.15));

        let sim = simulate_margin(
            breakdown.recommended_price,
            inputs.direct_unit_cost,
            inputs.loss_percent,
            inputs.fixed_cost_allocated,
            inputs.tax_percent,
            inputs.payment_fee_percent,
        )
        .unwrap();
        // Rounding the price up means the realized margin is at or above
        // the target, never below it.
        assert!(sim.real_margin_percent >= dec!(20));
    }

    #[test]
    fn recommended_price_applies_general_loss_with_the_same_division_convention_as_recipes() {
        let inputs = PriceInputs {
            direct_unit_cost: dec!(10),
            fixed_cost_allocated: dec!(0),
            loss_percent: dec!(20),
            tax_percent: dec!(0),
            payment_fee_percent: dec!(0),
            target_margin_percent: dec!(0),
        };
        // cost_with_loss = 10 / 0.8 = 12.5; loss_cost = 2.5
        let breakdown = recommended_price(&inputs).unwrap();
        assert_eq!(breakdown.loss_cost, dec!(2.5000));
        assert_eq!(breakdown.recommended_price, dec!(12.50));
    }

    #[test]
    fn recommended_price_rejects_unachievable_percentage_total() {
        let inputs = PriceInputs {
            direct_unit_cost: dec!(10),
            fixed_cost_allocated: dec!(0),
            loss_percent: dec!(0),
            tax_percent: dec!(40),
            payment_fee_percent: dec!(30),
            target_margin_percent: dec!(40),
        };
        assert!(matches!(
            recommended_price(&inputs),
            Err(DomainError::UnachievableMargin { .. })
        ));
    }

    #[test]
    fn recommended_price_rejects_loss_percent_at_or_above_100() {
        let inputs = PriceInputs {
            direct_unit_cost: dec!(10),
            fixed_cost_allocated: dec!(0),
            loss_percent: dec!(100),
            tax_percent: dec!(0),
            payment_fee_percent: dec!(0),
            target_margin_percent: dec!(0),
        };
        assert!(recommended_price(&inputs).is_err());
    }

    #[test]
    fn break_even_units_rounds_up_to_a_whole_unit() {
        // Fixed costs 5000, contribution margin 25 per unit -> exactly 200.
        assert_eq!(break_even_units(dec!(5000), dec!(35), dec!(10)).unwrap(), dec!(200));
        // Fixed costs 5001 -> 200.04 contribution units -> must round up to 201.
        assert_eq!(break_even_units(dec!(5001), dec!(35), dec!(10)).unwrap(), dec!(201));
    }

    #[test]
    fn break_even_rejects_non_positive_contribution_margin() {
        assert!(break_even_units(dec!(5000), dec!(10), dec!(10)).is_err());
    }

    #[test]
    fn margin_simulation_flags_underwater_practiced_price() {
        let sim = simulate_margin(dec!(8), dec!(10), dec!(0), dec!(0), dec!(0), dec!(0)).unwrap();
        assert!(sim.real_margin_amount < Decimal::ZERO);
        assert_eq!(sim.real_margin_percent, dec!(-25.00));
    }
}
