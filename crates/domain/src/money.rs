//! Helpers to move `Decimal` values in and out of the TEXT columns used for
//! money and quantities. Centralizing parsing here means a malformed row
//! always fails the same way, and call sites never touch `f64`.

use rust_decimal::Decimal;
use std::str::FromStr;

use crate::error::DomainError;

pub fn parse_decimal(field: &'static str, raw: &str) -> Result<Decimal, DomainError> {
    Decimal::from_str(raw).map_err(|_| DomainError::InvalidDecimal {
        field,
        raw: raw.to_string(),
    })
}

pub fn to_text(value: Decimal) -> String {
    value.normalize().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn round_trips_through_text() {
        let value = dec!(12.50);
        let text = to_text(value);
        assert_eq!(parse_decimal("price", &text).unwrap(), value);
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_decimal("price", "not-a-number").is_err());
    }
}
