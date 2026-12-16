use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::auth::{Action, AuthenticatedUser};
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
    pub fn as_str(self) -> &'static str {
        match self {
            FixedCostCategory::Aluguel => "aluguel",
            FixedCostCategory::Folha => "folha",
            FixedCostCategory::Energia => "energia",
            FixedCostCategory::Agua => "agua",
            FixedCostCategory::Servicos => "servicos",
            FixedCostCategory::Outros => "outros",
        }
    }

    pub fn parse(raw: &str) -> DomainResult<Self> {
        match raw {
            "aluguel" => Ok(FixedCostCategory::Aluguel),
            "folha" => Ok(FixedCostCategory::Folha),
            "energia" => Ok(FixedCostCategory::Energia),
            "agua" => Ok(FixedCostCategory::Agua),
            "servicos" => Ok(FixedCostCategory::Servicos),
            "outros" => Ok(FixedCostCategory::Outros),
            other => Err(DomainError::InvalidEnum {
                field: "category",
                raw: other.to_string(),
            }),
        }
    }
}

#[derive(Debug, Clone)]
pub struct FixedCost {
    pub id: String,
    pub name: String,
    pub category: FixedCostCategory,
    pub monthly_amount: Decimal,
    pub active: bool,
    pub effective_from: NaiveDate,
    pub effective_to: Option<NaiveDate>,
}

pub struct NewFixedCost {
    pub name: String,
    pub category: FixedCostCategory,
    pub monthly_amount: Decimal,
    pub effective_from: NaiveDate,
}

/// Fixed costs are a direct input to the recommended-price formula —
/// changing one moves every item's recommended price, which is just as
/// critical as overriding a single item's price by hand. Restricted the
/// same way, and audited the same way.
pub async fn create(
    pool: &SqlitePool,
    actor: &AuthenticatedUser,
    new_cost: NewFixedCost,
) -> DomainResult<String> {
    actor.role().require(Action::ManageCostsAndPricingParameters)?;

    let name = new_cost.name.trim().to_string();
    if name.is_empty() {
        return Err(DomainError::RequiredField { field: "name" });
    }
    if new_cost.monthly_amount < Decimal::ZERO {
        return Err(DomainError::NegativeValue {
            field: "fixed_cost.monthly_amount",
            value: new_cost.monthly_amount,
        });
    }

    let mut tx = pool.begin().await?;

    let id = Uuid::new_v4().to_string();
    sqlx::query(
        r#"
        INSERT INTO fixed_costs (id, name, category, monthly_amount, effective_from)
        VALUES (?, ?, ?, ?, ?)
        "#,
    )
    .bind(&id)
    .bind(&name)
    .bind(new_cost.category.as_str())
    .bind(to_text(new_cost.monthly_amount))
    .bind(new_cost.effective_from.format(DATE_FORMAT).to_string())
    .execute(&mut *tx)
    .await?;

    let audit_id = Uuid::new_v4().to_string();
    let new_value = serde_json::json!({
        "name": name,
        "category": new_cost.category.as_str(),
        "monthly_amount": to_text(new_cost.monthly_amount),
        "effective_from": new_cost.effective_from.format(DATE_FORMAT).to_string(),
    })
    .to_string();

    sqlx::query(
        r#"
        INSERT INTO audit_log (id, user_id, action, entity_type, entity_id, new_value_json)
        VALUES (?, ?, 'fixed_cost_created', 'fixed_cost', ?, ?)
        "#,
    )
    .bind(audit_id)
    .bind(actor.id())
    .bind(&id)
    .bind(new_value)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(id)
}

#[derive(sqlx::FromRow)]
struct FixedCostRow {
    id: String,
    name: String,
    category: String,
    monthly_amount: String,
    active: bool,
    effective_from: String,
    effective_to: Option<String>,
}

impl TryFrom<FixedCostRow> for FixedCost {
    type Error = DomainError;

    fn try_from(row: FixedCostRow) -> DomainResult<Self> {
        Ok(FixedCost {
            id: row.id,
            name: row.name,
            category: FixedCostCategory::parse(&row.category)?,
            monthly_amount: parse_decimal("fixed_cost.monthly_amount", &row.monthly_amount)?,
            active: row.active,
            effective_from: NaiveDate::parse_from_str(&row.effective_from, DATE_FORMAT)
                .map_err(|_| DomainError::InvalidStoredDate {
                    field: "effective_from",
                    raw: row.effective_from,
                })?,
            effective_to: row
                .effective_to
                .map(|raw| {
                    NaiveDate::parse_from_str(&raw, DATE_FORMAT).map_err(|_| DomainError::InvalidStoredDate {
                        field: "effective_to",
                        raw,
                    })
                })
                .transpose()?,
        })
    }
}

/// Every fixed cost (active or not — editing one is really "deactivate
/// this, create a replacement," so old ones need to stay visible), ordered
/// by name. The handful of recurring bills a small business tracks here
/// will never need pagination. A monthly rent/payroll figure is financial
/// data the same way an item's average cost is — restricted the same way,
/// to whoever can [`Action::ViewFinancialReports`].
pub async fn list_all(pool: &SqlitePool, actor: &AuthenticatedUser) -> DomainResult<Vec<FixedCost>> {
    actor.role().require(Action::ViewFinancialReports)?;

    let rows = sqlx::query_as::<_, FixedCostRow>(
        r#"
        SELECT id, name, category, monthly_amount, active, effective_from, effective_to
        FROM fixed_costs
        ORDER BY name
        "#,
    )
    .fetch_all(pool)
    .await?;

    rows.into_iter().map(FixedCost::try_from).collect()
}

/// Deactivating a fixed cost (e.g. a contract that ended) is restricted and
/// audited the same way creating one is — it stops contributing to
/// [`sum_active_monthly_total`] from the next calculation onward, same as
/// create() starts one contributing.
pub async fn set_active(
    pool: &SqlitePool,
    actor: &AuthenticatedUser,
    fixed_cost_id: &str,
    active: bool,
) -> DomainResult<()> {
    actor.role().require(Action::ManageCostsAndPricingParameters)?;

    let mut tx = pool.begin().await?;

    let result = sqlx::query("UPDATE fixed_costs SET active = ? WHERE id = ?")
        .bind(active)
        .bind(fixed_cost_id)
        .execute(&mut *tx)
        .await?;

    if result.rows_affected() == 0 {
        return Err(DomainError::FixedCostNotFound {
            fixed_cost_id: fixed_cost_id.to_string(),
        });
    }

    let audit_id = Uuid::new_v4().to_string();
    let action_name = if active { "fixed_cost_reactivated" } else { "fixed_cost_deactivated" };
    sqlx::query(
        r#"
        INSERT INTO audit_log (id, user_id, action, entity_type, entity_id)
        VALUES (?, ?, ?, 'fixed_cost', ?)
        "#,
    )
    .bind(audit_id)
    .bind(actor.id())
    .bind(action_name)
    .bind(fixed_cost_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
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
