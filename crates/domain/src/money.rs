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

/// Parses a decimal a *person* typed into a form — as opposed to
/// [`parse_decimal`], which reads a value this application itself wrote to
/// a TEXT column and treats a failure as corrupted internal data. Lives in
/// this crate (rather than next to the IPC layer that's its only caller
/// today) specifically so its logic is covered by this crate's own test
/// suite instead of one gated behind the Tauri app's native build
/// dependencies.
///
/// Accepts the Brazilian comma-decimal convention ("1,5") as well as the
/// plain dot form a value read back from this application already uses
/// ("1.5") — a user typing what their keyboard naturally produces, or
/// editing a value this application displayed to them, should not be told
/// their input is invalid.
///
/// Rejects one specific shape instead of guessing: a bare dot with exactly
/// three digits after it and a nonzero integer part (e.g. "1.234") reads
/// equally plausibly as "1234" (dot as a thousands separator) or as "one
/// and 234 thousandths," and guessing wrong on a cost/price/quantity input
/// is a silent, expensive mistake. "0.234" is left alone — a zero integer
/// part makes the thousands-grouping reading nonsensical, so it's
/// unambiguous.
pub fn parse_user_input(field_label: &str, raw: &str) -> Result<Decimal, DomainError> {
    let trimmed = raw.trim();
    let normalized = match (trimmed.contains(','), trimmed.contains('.')) {
        // Both present: "." is a thousands separator, "," is the decimal
        // point (e.g. "1.234,56").
        (true, true) => trimmed.replace('.', "").replace(',', "."),
        // Only a comma: it's the decimal point (e.g. "1,5").
        (true, false) => trimmed.replace(',', "."),
        (false, true) => {
            let (int_part, frac_part) = trimmed.split_once('.').unwrap_or((trimmed, ""));
            let looks_like_grouped_thousands =
                frac_part.len() == 3 && int_part.parse::<u64>().is_ok_and(|n| n != 0);
            if looks_like_grouped_thousands {
                return Err(DomainError::AmbiguousDecimalSeparator {
                    field: field_label.to_string(),
                    raw: raw.to_string(),
                });
            }
            trimmed.to_string()
        }
        (false, false) => trimmed.to_string(),
    };

    Decimal::from_str(&normalized).map_err(|_| DomainError::InvalidUserDecimal {
        field: field_label.to_string(),
        raw: raw.to_string(),
    })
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

    #[test]
    fn parse_user_input_accepts_plain_dot_decimal() {
        assert_eq!(parse_user_input("x", "1234.56").unwrap(), dec!(1234.56));
    }

    #[test]
    fn parse_user_input_accepts_comma_decimal() {
        assert_eq!(parse_user_input("x", "1,5").unwrap(), dec!(1.5));
    }

    #[test]
    fn parse_user_input_accepts_a_comma_decimal_with_three_digits() {
        // The exact shape that regressed round-tripping a value this
        // application itself displayed back with a dot: once the frontend
        // shows/edits it with a comma, three decimal digits are no longer
        // ambiguous, because the comma already says unambiguously which
        // character is the decimal point.
        assert_eq!(parse_user_input("x", "2,125").unwrap(), dec!(2.125));
    }

    #[test]
    fn parse_user_input_accepts_fully_grouped_pt_br_amount() {
        assert_eq!(parse_user_input("x", "1.234,56").unwrap(), dec!(1234.56));
    }

    #[test]
    fn parse_user_input_accepts_a_small_fraction_with_a_zero_integer_part() {
        assert_eq!(parse_user_input("x", "0.234").unwrap(), dec!(0.234));
    }

    #[test]
    fn parse_user_input_accepts_a_two_digit_dot_decimal_even_with_a_nonzero_integer_part() {
        // Thousands groups are always 3 digits — 2 after the dot can only
        // be a real decimal, never grouping.
        assert_eq!(parse_user_input("x", "12.30").unwrap(), dec!(12.30));
    }

    #[test]
    fn parse_user_input_rejects_an_ambiguous_bare_dot_grouped_amount() {
        assert!(matches!(
            parse_user_input("valor", "1.234"),
            Err(DomainError::AmbiguousDecimalSeparator { .. })
        ));
    }

    #[test]
    fn parse_user_input_rejects_garbage() {
        assert!(matches!(
            parse_user_input("x", "not-a-number"),
            Err(DomainError::InvalidUserDecimal { .. })
        ));
    }
}
