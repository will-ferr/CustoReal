use custoreal_domain::auth::AuthenticatedUser;
use rust_decimal::Decimal;
use serde::Serialize;

/// The user-facing identity of a logged-in session — never the password
/// hash, never anything beyond what the UI needs to render "logged in as
/// X (role)" and decide which screens/actions to show.
#[derive(Debug, Serialize)]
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
