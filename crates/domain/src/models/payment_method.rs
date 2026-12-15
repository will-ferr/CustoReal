use rust_decimal::Decimal;
use sqlx::SqlitePool;

use crate::error::{DomainError, DomainResult};
use crate::money::parse_decimal;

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
