use rust_decimal::Decimal;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::error::DomainResult;
use crate::money::{parse_decimal, to_text};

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
    pub effective_from: String,
}

pub async fn create(pool: &SqlitePool, new_cost: NewFixedCost) -> DomainResult<String> {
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
    .bind(&new_cost.effective_from)
    .execute(pool)
    .await?;

    Ok(id)
}

/// Sum of every active fixed cost's monthly amount — the numerator the
/// pricing engine divides by estimated sales volume to get a per-unit
/// allocation.
pub async fn sum_active_monthly_total(pool: &SqlitePool) -> DomainResult<Decimal> {
    let rows: Vec<(String,)> =
        sqlx::query_as("SELECT monthly_amount FROM fixed_costs WHERE active = 1")
            .fetch_all(pool)
            .await?;

    let mut total = Decimal::ZERO;
    for (raw,) in rows {
        total += parse_decimal("fixed_cost.monthly_amount", &raw)?;
    }
    Ok(total)
}
