use custoreal_domain::auth::{Action, AuthenticatedUser};
use custoreal_domain::backup::BackupInfo;
use custoreal_domain::models::fixed_cost::FixedCost;
use custoreal_domain::models::item::Item;
use custoreal_domain::models::payment_method::PaymentMethod;
use custoreal_domain::models::pricing_params::PricingParameters;
use custoreal_domain::models::unit::UnitOfMeasure;
use custoreal_domain::pricing::RecommendedPriceResult;
use custoreal_domain::sale::{SaleOrderSummary, SaleReceipt, SaleReceiptLine};
use custoreal_domain::stock::{ItemLot, StockMovement};
use rust_decimal::Decimal;
use serde::Serialize;

use crate::error::{AppError, AppResult};

/// The user-facing identity of a logged-in session — never the password
/// hash, never anything beyond what the UI needs to render "logged in as
/// X (role)" and decide which screens/actions to show.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserDto {
    pub id: String,
    pub username: String,
    pub role: String,
}

impl From<&AuthenticatedUser> for UserDto {
    fn from(user: &AuthenticatedUser) -> Self {
        UserDto {
            id: user.id().to_string(),
            username: user.username().to_string(),
            role: user.role().as_str().to_string(),
        }
    }
}

/// Formats a `Decimal` the one way it's allowed to cross the IPC boundary:
/// as a plain decimal string. The frontend is JavaScript, whose only
/// numeric type is an IEEE-754 double — serializing money/quantities as a
/// JSON number would round-trip them through float precision before the
/// user ever sees a total. Every DTO field that holds money or a stock
/// quantity goes through this, and the frontend only ever formats/displays
/// these strings; it does not parse them back into a JS number to compute
/// with. All arithmetic stays in Rust.
pub fn money(value: Decimal) -> String {
    custoreal_domain::money::to_text(value)
}

/// The inverse of [`money`], for the one place it's needed: a command
/// receiving a quantity/money field the user typed into a form. Thin
/// wrapper over `custoreal_domain::money::parse_user_input` — the actual
/// parsing/normalization logic lives there specifically so it's covered by
/// the domain crate's own test suite rather than one gated behind this
/// app's native build dependencies. A malformed or ambiguous value here is
/// bad input from this call's own caller, not an internal problem, so it
/// always becomes `AppError::Validation`, never `Internal`.
pub fn parse_money(field_label: &str, raw: &str) -> AppResult<Decimal> {
    custoreal_domain::money::parse_user_input(field_label, raw)
        .map_err(|err| AppError::Validation(err.to_string()))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnitDto {
    pub id: i64,
    pub code: String,
    pub description: String,
    pub allows_fraction: bool,
}

impl From<&UnitOfMeasure> for UnitDto {
    fn from(unit: &UnitOfMeasure) -> Self {
        UnitDto {
            id: unit.id,
            code: unit.code.clone(),
            description: unit.description.clone(),
            allows_fraction: unit.allows_fraction,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemDto {
    pub id: String,
    pub sku: Option<String>,
    pub barcode: Option<String>,
    pub name: String,
    pub item_type: String,
    pub unit_id: i64,
    pub track_stock: bool,
    pub allow_negative_stock: bool,
    pub min_stock_qty: String,
    pub current_stock_qty: String,
    /// `None` for a role without [`Action::ViewFinancialReports`] (Caixa,
    /// Estoque) — the role matrix keeps those two out of cost/margin data,
    /// and hiding the column in the UI alone wouldn't actually enforce
    /// that: the command response itself must not carry the number, since
    /// devtools can read it regardless of what the UI renders.
    pub average_cost: Option<String>,
    pub last_purchase_cost: Option<String>,
    pub sale_price: String,
    pub active: bool,
}

impl ItemDto {
    pub fn for_actor(item: &Item, actor: &AuthenticatedUser) -> Self {
        let can_view_costs = actor.role().allows(Action::ViewFinancialReports);

        ItemDto {
            id: item.id.clone(),
            sku: item.sku.clone(),
            barcode: item.barcode.clone(),
            name: item.name.clone(),
            item_type: item.item_type.as_str().to_string(),
            unit_id: item.unit_id,
            track_stock: item.track_stock,
            allow_negative_stock: item.allow_negative_stock,
            min_stock_qty: money(item.min_stock_qty),
            current_stock_qty: money(item.current_stock_qty),
            average_cost: can_view_costs.then(|| money(item.average_cost)),
            last_purchase_cost: can_view_costs.then(|| money(item.last_purchase_cost)),
            sale_price: money(item.sale_price),
            active: item.active,
        }
    }
}

/// The card/cash/pix option a sale can be settled with. `fee_percent` is
/// shown to every logged-in session regardless of
/// [`Action::ViewFinancialReports`] — unlike an item's cost, a payment
/// processor's fee rate isn't internal business data; it's printed on the
/// card machine docked at the till.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaymentMethodDto {
    pub id: i64,
    pub name: String,
    pub fee_percent: String,
    pub active: bool,
}

impl From<&PaymentMethod> for PaymentMethodDto {
    fn from(payment_method: &PaymentMethod) -> Self {
        PaymentMethodDto {
            id: payment_method.id,
            name: payment_method.name.clone(),
            fee_percent: money(payment_method.fee_percent),
            active: payment_method.active,
        }
    }
}

/// A recurring monthly bill (rent, payroll, utilities, ...). Every command
/// returning this requires [`Action::ViewFinancialReports`] — see
/// `fixed_cost::list_all`'s own check, which this DTO exists downstream of.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FixedCostDto {
    pub id: String,
    pub name: String,
    pub category: String,
    pub monthly_amount: String,
    pub active: bool,
    pub effective_from: String,
    pub effective_to: Option<String>,
}

impl From<&FixedCost> for FixedCostDto {
    fn from(cost: &FixedCost) -> Self {
        FixedCostDto {
            id: cost.id.clone(),
            name: cost.name.clone(),
            category: cost.category.as_str().to_string(),
            monthly_amount: money(cost.monthly_amount),
            active: cost.active,
            effective_from: cost.effective_from.format("%Y-%m-%d").to_string(),
            effective_to: cost.effective_to.map(|date| date.format("%Y-%m-%d").to_string()),
        }
    }
}

/// The sale-side inputs the pricing engine is built on (tax, default
/// payment method, shrinkage, target margin, estimated monthly volume).
/// Same restriction as `FixedCostDto` — these numbers are exactly what the
/// recommended-price calculation is derived from.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PricingParametersDto {
    pub id: String,
    pub tax_percent: String,
    pub default_loss_percent: String,
    pub target_margin_percent: String,
    pub estimated_monthly_sales_qty: String,
    pub default_payment_method_id: Option<i64>,
}

impl From<&PricingParameters> for PricingParametersDto {
    fn from(params: &PricingParameters) -> Self {
        PricingParametersDto {
            id: params.id.clone(),
            tax_percent: money(params.tax_percent),
            default_loss_percent: money(params.default_loss_percent),
            target_margin_percent: money(params.target_margin_percent),
            estimated_monthly_sales_qty: money(params.estimated_monthly_sales_qty),
            default_payment_method_id: params.default_payment_method_id,
        }
    }
}

/// The recommended-price breakdown for one item — see
/// `pricing::calculate_and_record`'s own `Action::ViewFinancialReports`
/// check, which every path producing this DTO goes through first.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PriceCalculationDto {
    pub direct_unit_cost: String,
    pub loss_cost: String,
    pub fixed_cost_allocated: String,
    pub recommended_price: String,
    pub practiced_price: String,
    pub real_margin_percent: Option<String>,
    pub warnings: Vec<String>,
}

impl From<RecommendedPriceResult> for PriceCalculationDto {
    fn from(result: RecommendedPriceResult) -> Self {
        PriceCalculationDto {
            direct_unit_cost: money(result.direct_unit_cost),
            loss_cost: money(result.loss_cost),
            fixed_cost_allocated: money(result.fixed_cost_allocated),
            recommended_price: money(result.recommended_price),
            practiced_price: money(result.practiced_price),
            real_margin_percent: result.real_margin_percent.map(money),
            warnings: result.warnings,
        }
    }
}

/// One entry in an item's stock ledger. `unit_cost` is redacted the same
/// way `ItemDto::for_actor`'s cost fields are — whoever logged the
/// movement may have typed the cost in themselves (see `receive_purchase`'s
/// own doc comment on why that's fine), but a *different* viewer without
/// [`Action::ViewFinancialReports`] reading it back later is exactly the
/// cost-report access the role matrix keeps Caixa/Estoque out of.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StockMovementDto {
    pub id: String,
    pub movement_type: String,
    pub quantity: String,
    pub unit_cost: Option<String>,
    pub note: Option<String>,
    pub created_by_username: Option<String>,
    pub created_at: String,
}

impl StockMovementDto {
    pub fn for_actor(movement: &StockMovement, actor: &AuthenticatedUser) -> Self {
        let can_view_costs = actor.role().allows(Action::ViewFinancialReports);

        StockMovementDto {
            id: movement.id.clone(),
            movement_type: movement.movement_type.clone(),
            quantity: money(movement.quantity),
            unit_cost: can_view_costs.then(|| money(movement.unit_cost)),
            note: movement.note.clone(),
            created_by_username: movement.created_by_username.clone(),
            created_at: movement.created_at.clone(),
        }
    }
}

/// A still-open stock lot, same cost-redaction rule as [`StockMovementDto`].
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemLotDto {
    pub id: String,
    pub lot_code: Option<String>,
    pub expiry_date: Option<String>,
    pub quantity: String,
    pub unit_cost: Option<String>,
}

impl ItemLotDto {
    pub fn for_actor(lot: &ItemLot, actor: &AuthenticatedUser) -> Self {
        let can_view_costs = actor.role().allows(Action::ViewFinancialReports);

        ItemLotDto {
            id: lot.id.clone(),
            lot_code: lot.lot_code.clone(),
            expiry_date: lot.expiry_date.map(|date| date.format("%Y-%m-%d").to_string()),
            quantity: money(lot.quantity),
            unit_cost: can_view_costs.then(|| money(lot.unit_cost)),
        }
    }
}

/// One line of a finalized sale's receipt. `unitPrice`/`totalPrice` are the
/// item's own practiced sale price — not cost/margin data — so unlike
/// `StockMovementDto`/`ItemLotDto` there is nothing here to redact for a
/// role without `Action::ViewFinancialReports`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaleReceiptLineDto {
    pub item_id: String,
    pub item_name: String,
    pub quantity: String,
    pub unit_price: String,
    pub total_price: String,
}

impl From<&SaleReceiptLine> for SaleReceiptLineDto {
    fn from(line: &SaleReceiptLine) -> Self {
        SaleReceiptLineDto {
            item_id: line.item_id.clone(),
            item_name: line.item_name.clone(),
            quantity: money(line.quantity),
            unit_price: money(line.unit_price),
            total_price: money(line.total_price),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaleReceiptDto {
    pub order_id: String,
    pub total_amount: String,
    pub payment_method_id: Option<i64>,
    pub lines: Vec<SaleReceiptLineDto>,
}

impl From<SaleReceipt> for SaleReceiptDto {
    fn from(receipt: SaleReceipt) -> Self {
        SaleReceiptDto {
            order_id: receipt.order_id,
            total_amount: money(receipt.total_amount),
            payment_method_id: receipt.payment_method_id,
            lines: receipt.lines.iter().map(SaleReceiptLineDto::from).collect(),
        }
    }
}

/// One row of the till's own order history — see `sale::list_recent`'s
/// own doc comment on why `total_amount` needs no redaction here either.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaleOrderSummaryDto {
    pub id: String,
    pub status: String,
    pub total_amount: String,
    pub payment_method_name: Option<String>,
    pub opened_by_username: Option<String>,
    pub opened_at: String,
}

impl From<&SaleOrderSummary> for SaleOrderSummaryDto {
    fn from(order: &SaleOrderSummary) -> Self {
        SaleOrderSummaryDto {
            id: order.id.clone(),
            status: order.status.clone(),
            total_amount: money(order.total_amount),
            payment_method_name: order.payment_method_name.clone(),
            opened_by_username: order.opened_by_username.clone(),
            opened_at: order.opened_at.clone(),
        }
    }
}

/// One backup file, as offered for restore in the settings screen.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupInfoDto {
    pub file_name: String,
    pub created_at: String,
    pub size_bytes: u64,
}

impl From<&BackupInfo> for BackupInfoDto {
    fn from(info: &BackupInfo) -> Self {
        BackupInfoDto {
            file_name: info.file_name.clone(),
            created_at: info.created_at.to_rfc3339(),
            size_bytes: info.size_bytes,
        }
    }
}
