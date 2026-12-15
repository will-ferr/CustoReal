use std::str::FromStr;

use custoreal_domain::auth::{Action, AuthenticatedUser};
use custoreal_domain::models::item::Item;
use custoreal_domain::models::unit::UnitOfMeasure;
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
/// receiving a quantity/money field the user typed into a form. A
/// malformed value here is bad input from this call's own caller, not an
/// internal problem — mapped straight to `AppError::Validation` rather than
/// going through `DomainError::InvalidDecimal` (which, in every other
/// context that error means "a row in our own database is corrupted," and
/// is treated as `Internal` accordingly).
///
/// Accepts the Brazilian comma-decimal convention ("1,5") as well as the
/// plain dot form a value read back from the backend already uses ("1.5")
/// — a user typing what their keyboard naturally produces should not be
/// told their input is invalid.
pub fn parse_money(field_label: &str, raw: &str) -> AppResult<Decimal> {
    let trimmed = raw.trim();
    let normalized = match (trimmed.contains(','), trimmed.contains('.')) {
        // Both present: "." is a thousands separator, "," is the decimal
        // point (e.g. "1.234,56").
        (true, true) => trimmed.replace('.', "").replace(',', "."),
        // Only a comma: it's the decimal point (e.g. "1,5").
        (true, false) => trimmed.replace(',', "."),
        // Only a dot, or neither: already in the form Decimal::from_str
        // expects.
        (false, _) => trimmed.to_string(),
    };

    Decimal::from_str(&normalized)
        .map_err(|_| AppError::Validation(format!("{field_label} inválido: '{raw}'")))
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
