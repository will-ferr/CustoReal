use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::auth::{Action, Role};
use crate::error::{DomainError, DomainResult};
use crate::money::{parse_decimal, to_text};

const DATE_FORMAT: &str = "%Y-%m-%d";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixedCostCategory {
    Aluguel,
    Folha,
    Energia,
    Agua,
    Servicos,
    Outros,
}

impl FixedCostCategory {
    fn as_str(self) -> &'static str {
        match self {
            FixedCostCategory::Aluguel => "aluguel",
            FixedCostCategory::Folha => "folha",
            FixedCostCategory::Energia => "energia",
            FixedCostCategory::Agua => "agua",
            FixedCostCategory::Servicos => "servicos",
            FixedCostCategory::Outros => "outros",
        }
    }
}

pub struct NewFixedCost {
    pub name: String,
    pub category: FixedCostCategory,
    pub monthly_amount: Decimal,
    pub effective_from: NaiveDate,
}

/// Fixed costs are a direct input to the recommended-price formula, so
/// changing them is restricted the same way overriding a price is.
pub async fn create(
    pool: &SqlitePool,
    acting_role: Role,
    new_cost: NewFixedCost,
) -> DomainResult<String> {
    acting_role.require(Action::ManageCostsAndPricingParameters)?;

    if new_cost.monthly_amount < Decimal::ZERO {
        return Err(DomainError::NegativeValue {
            field: "fixed_cost.monthly_amount",
            value: new_cost.monthly_amount,
        });
    }

    let id = Uuid::new_v4().to_string();

    sqlx::query(
        r#"
        INSERT INTO fixed_costs (id, name, category, monthly_amount, effective_from)
        VALUES (?, ?, ?, ?, ?)
        "#,
    )
    .bind(&id)
    .bind(&new_cost.name)
    .bind(new_cost.category.as_str())
    .bind(to_text(new_cost.monthly_amount))
    .bind(new_cost.effective_from.format(DATE_FORMAT).to_string())
    .execute(pool)
    .await?;

    Ok(id)
}

/// Sum of every fixed cost's monthly amount that is active AND actually in
/// force on `reference_date` — the numerator the pricing engine divides by
/// estimated sales volume to get a per-unit allocation. A cost whose
/// effective window has not started yet, or has already ended, must not
/// inflate today's allocation.
///
/// Both the stored dates and `reference_date` always go through
/// `NaiveDate::format(DATE_FORMAT)`, so the plain string comparison SQLite
/// does here is guaranteed to agree with calendar order — there is no path
/// that stores a full timestamp instead of a bare date.
pub async fn sum_active_monthly_total(
    pool: &SqlitePool,
    reference_date: NaiveDate,
) -> DomainResult<Decimal> {
    let reference = reference_date.format(DATE_FORMAT).to_string();

    let rows: Vec<(String,)> = sqlx::query_as(
        r#"
        SELECT monthly_amount FROM fixed_costs
        WHERE active = 1
          AND effective_from <= ?
          AND (effective_to IS NULL OR effective_to >= ?)
        "#,
    )
    .bind(&reference)
    .bind(&reference)
    .fetch_all(pool)
    .await?;

    let mut total = Decimal::ZERO;
    for (raw,) in rows {
        total += parse_decimal("fixed_cost.monthly_amount", &raw)?;
    }
    Ok(total)
}
