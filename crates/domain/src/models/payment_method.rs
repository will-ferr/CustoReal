use rust_decimal::Decimal;
use sqlx::SqlitePool;

use crate::error::{DomainError, DomainResult};
use crate::money::parse_decimal;

#[derive(Debug, Clone)]
pub struct PaymentMethod {
    pub id: i64,
    pub name: String,
    pub fee_percent: Decimal,
    pub active: bool,
}

#[derive(sqlx::FromRow)]
struct PaymentMethodRow {
    id: i64,
    name: String,
    fee_percent: String,
    active: bool,
}

impl TryFrom<PaymentMethodRow> for PaymentMethod {
    type Error = DomainError;

    fn try_from(row: PaymentMethodRow) -> DomainResult<Self> {
        Ok(PaymentMethod {
            id: row.id,
            name: row.name,
            fee_percent: parse_decimal("payment_method.fee_percent", &row.fee_percent)?,
            active: row.active,
        })
    }
}

/// The reference list — small and seeded at install time, grown only
/// rarely by whoever manages pricing parameters, so no pagination.
pub async fn list_all(pool: &SqlitePool) -> DomainResult<Vec<PaymentMethod>> {
    let rows = sqlx::query_as::<_, PaymentMethodRow>(
        "SELECT id, name, fee_percent, active FROM payment_methods ORDER BY name",
    )
    .fetch_all(pool)
    .await?;

    rows.into_iter().map(PaymentMethod::try_from).collect()
}

/// Looks up an active payment method's fee percentage. Returns an error
/// rather than defaulting to zero on a missing/inactive id: silently
/// treating an unknown payment method as fee-free would quietly undercharge
/// every price calculated against it.
pub async fn fee_percent(pool: &SqlitePool, payment_method_id: i64) -> DomainResult<Decimal> {
    let raw: Option<String> = sqlx::query_scalar(
        "SELECT fee_percent FROM payment_methods WHERE id = ? AND active = 1",
    )
    .bind(payment_method_id)
    .fetch_optional(pool)
    .await?;

    let raw = raw.ok_or(DomainError::PaymentMethodNotFound { payment_method_id })?;
    parse_decimal("payment_method.fee_percent", &raw)
}
