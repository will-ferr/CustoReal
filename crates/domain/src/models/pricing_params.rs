use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::auth::{Action, AuthenticatedUser};
use crate::error::{DomainError, DomainResult};
use crate::models::payment_method;
use crate::money::{parse_decimal, to_text};

const DATE_FORMAT: &str = "%Y-%m-%d";

#[derive(Debug, Clone)]
pub struct PricingParameters {
    pub id: String,
    pub tax_percent: Decimal,
    pub default_loss_percent: Decimal,
    pub target_margin_percent: Decimal,
    pub estimated_monthly_sales_qty: Decimal,
    pub default_payment_method_id: Option<i64>,
}

pub struct NewPricingParameters {
    pub tax_percent: Decimal,
    pub default_loss_percent: Decimal,
    pub target_margin_percent: Decimal,
    pub estimated_monthly_sales_qty: Decimal,
    pub default_payment_method_id: Option<i64>,
    pub effective_from: NaiveDate,
}

/// Mirrors the same checks `pricing::engine` applies when it actually runs
/// the formula — enforced here too, not just at the Tauri command, so bad
/// parameters are rejected at the moment they're saved instead of
/// resurfacing later as a confusing `UnachievableMargin`/
/// `NonPositiveQuantity` on every subsequent price calculation, far from
/// the field that was actually wrong.
async fn validate(
    pool: &SqlitePool,
    params: &NewPricingParameters,
    reference_date: NaiveDate,
) -> DomainResult<Decimal> {
    // set_active below activates this row immediately regardless of
    // effective_from, and find_active ignores the column entirely — unlike
    // fixed_cost, there is no scheduling mechanism here, so a future date
    // would just be silently treated as "now," leaving the person who set
    // it believing a change is scheduled when it's already live. Rejecting
    // it is simpler than half-building a feature nothing else honors.
    if params.effective_from > reference_date {
        return Err(DomainError::InvalidArgument {
            field: "effective_from",
            reason: "não pode ser uma data futura — os parâmetros entram em vigor imediatamente",
        });
    }

    if params.tax_percent < Decimal::ZERO {
        return Err(DomainError::InvalidPercentage {
            field: "tax_percent",
            value: params.tax_percent,
        });
    }
    if params.target_margin_percent < Decimal::ZERO {
        return Err(DomainError::InvalidPercentage {
            field: "target_margin_percent",
            value: params.target_margin_percent,
        });
    }
    if !(Decimal::ZERO..Decimal::ONE_HUNDRED).contains(&params.default_loss_percent) {
        return Err(DomainError::InvalidPercentage {
            field: "default_loss_percent",
            value: params.default_loss_percent,
        });
    }
    if params.estimated_monthly_sales_qty <= Decimal::ZERO {
        return Err(DomainError::NonPositiveQuantity {
            value: params.estimated_monthly_sales_qty,
        });
    }

    // payment_method::fee_percent already errors on a missing/inactive id
    // (PaymentMethodNotFound) — reusing it here means an id that doesn't
    // exist, or was deactivated after being picked, is caught now rather
    // than surfacing as a foreign-key failure on this INSERT or a
    // confusing error the next time a price gets calculated.
    let payment_fee_percent = match params.default_payment_method_id {
        Some(id) => payment_method::fee_percent(pool, id).await?,
        None => Decimal::ZERO,
    };

    let total = params.tax_percent + payment_fee_percent + params.target_margin_percent;
    if total >= Decimal::ONE_HUNDRED {
        return Err(DomainError::UnachievableMargin { total });
    }

    Ok(payment_fee_percent)
}

/// Deactivates whatever parameter set is currently active and inserts the
/// new one in the same transaction, so there is never a moment with zero or
/// two active rows and every past calculation keeps pointing at the
/// parameters that were actually in force when it ran.
///
/// `reference_date` is the caller's notion of "today" (local date, not
/// UTC) and is used only to reject a future `effective_from` — see
/// [`validate`] for why that's necessary.
pub async fn set_active(
    pool: &SqlitePool,
    actor: &AuthenticatedUser,
    new_params: NewPricingParameters,
    reference_date: NaiveDate,
) -> DomainResult<String> {
    actor.role().require(Action::ManageCostsAndPricingParameters)?;

    let payment_fee_percent = validate(pool, &new_params, reference_date).await?;

    let mut tx = pool.begin().await?;

    sqlx::query("UPDATE pricing_parameters SET active = 0 WHERE active = 1")
        .execute(&mut *tx)
        .await?;

    let id = Uuid::new_v4().to_string();
    let effective_from = new_params.effective_from.format(DATE_FORMAT).to_string();
    sqlx::query(
        r#"
        INSERT INTO pricing_parameters (
            id, tax_percent, default_loss_percent, target_margin_percent,
            estimated_monthly_sales_qty, default_payment_method_id, effective_from
        ) VALUES (?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(&id)
    .bind(to_text(new_params.tax_percent))
    .bind(to_text(new_params.default_loss_percent))
    .bind(to_text(new_params.target_margin_percent))
    .bind(to_text(new_params.estimated_monthly_sales_qty))
    .bind(new_params.default_payment_method_id)
    .bind(&effective_from)
    .execute(&mut *tx)
    .await?;

    let audit_id = Uuid::new_v4().to_string();
    let new_value = serde_json::json!({
        "tax_percent": to_text(new_params.tax_percent),
        "default_loss_percent": to_text(new_params.default_loss_percent),
        "target_margin_percent": to_text(new_params.target_margin_percent),
        "estimated_monthly_sales_qty": to_text(new_params.estimated_monthly_sales_qty),
        "default_payment_method_id": new_params.default_payment_method_id,
        "resolved_payment_fee_percent": to_text(payment_fee_percent),
        "effective_from": effective_from,
    })
    .to_string();

    sqlx::query(
        r#"
        INSERT INTO audit_log (id, user_id, action, entity_type, entity_id, new_value_json)
        VALUES (?, ?, 'pricing_parameters_changed', 'pricing_parameters', ?, ?)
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
struct PricingParametersRow {
    id: String,
    tax_percent: String,
    default_loss_percent: String,
    target_margin_percent: String,
    estimated_monthly_sales_qty: String,
    default_payment_method_id: Option<i64>,
}

/// The parameters the pricing engine currently runs on (tax, default
/// payment method, shrinkage, target margin, estimated volume) are exactly
/// what a recommended price is derived from — restricted to whoever can
/// [`Action::ViewFinancialReports`], the same as the fixed costs and the
/// calculation itself.
pub async fn find_active(pool: &SqlitePool, actor: &AuthenticatedUser) -> DomainResult<PricingParameters> {
    actor.role().require(Action::ViewFinancialReports)?;

    let row = sqlx::query_as::<_, PricingParametersRow>(
        r#"
        SELECT id, tax_percent, default_loss_percent, target_margin_percent,
               estimated_monthly_sales_qty, default_payment_method_id
        FROM pricing_parameters WHERE active = 1
        "#,
    )
    .fetch_optional(pool)
    .await?
    .ok_or(DomainError::NoActivePricingParameters)?;

    Ok(PricingParameters {
        id: row.id,
        tax_percent: parse_decimal("tax_percent", &row.tax_percent)?,
        default_loss_percent: parse_decimal("default_loss_percent", &row.default_loss_percent)?,
        target_margin_percent: parse_decimal(
            "target_margin_percent",
            &row.target_margin_percent,
        )?,
        estimated_monthly_sales_qty: parse_decimal(
            "estimated_monthly_sales_qty",
            &row.estimated_monthly_sales_qty,
        )?,
        default_payment_method_id: row.default_payment_method_id,
    })
}
