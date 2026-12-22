import type { DecimalString } from "../types";

/** Renders a backend decimal string for display only — e.g. "12.5" ->
 * "R$ 12,50". This is the one place a `DecimalString` is allowed to pass
 * through `Number`: the result is only ever rendered, never fed back into
 * another calculation or sent back to a command, so there is no float
 * precision to accumulate. Falls back to the raw string if it somehow
 * isn't parseable, rather than showing "R$ NaN". */
export function formatCurrency(value: DecimalString): string {
  const parsed = Number(value);
  if (Number.isNaN(parsed)) return value;
  return parsed.toLocaleString("pt-BR", { style: "currency", currency: "BRL" });
}

/** Renders a byte count (a backup file's size) as "12,3 MB" — display
 * only, same as `formatCurrency`/`formatQuantity` above. */
export function formatFileSize(bytes: number): string {
  const units = ["B", "KB", "MB", "GB"];
  let value = bytes;
  let unitIndex = 0;
  while (value >= 1024 && unitIndex < units.length - 1) {
    value /= 1024;
    unitIndex += 1;
  }
  const digits = unitIndex === 0 ? 0 : 1;
  return `${value.toLocaleString("pt-BR", { maximumFractionDigits: digits })} ${units[unitIndex]}`;
}

/** Same display-only caveat as `formatCurrency`, for a plain quantity
 * (stock counts, recipe amounts) rather than money. */
export function formatQuantity(value: DecimalString): string {
  const parsed = Number(value);
  if (Number.isNaN(parsed)) return value;
  return parsed.toLocaleString("pt-BR", { maximumFractionDigits: 3 });
}

/** Converts a backend decimal string into the form an *editable* text
 * input should show/send — dot replaced with comma, otherwise untouched.
 * Unlike `formatCurrency`/`formatQuantity`, this is not display-only: the
 * result is exactly what the input's value becomes, and exactly what gets
 * sent back to a command if the user submits without touching it.
 *
 * Every form field editing a quantity/money value loaded from the backend
 * must go through this, not the raw DTO string. The backend's
 * `parse_money` rejects a bare dot with exactly 3 digits after it (e.g.
 * "1.234") as an ambiguous thousands-vs-decimal separator — a value with
 * 3 decimal places loaded straight from `to_text`'s dot-decimal output
 * (e.g. a quantity of "2.125") would hit exactly that rejection on an
 * unrelated edit (even just renaming the item) if shown with a dot
 * instead of a comma. */
export function toInputDecimal(value: DecimalString): string {
  return value.replace(".", ",");
}

/** Today's date as YYYY-MM-DD in the machine's local timezone — NOT
 * `new Date().toISOString().slice(0, 10)`, which is UTC and in Brazil
 * (UTC-3) rolls over to "tomorrow" for the last three hours of every day.
 * Any form defaulting an `effective_from`-style field must use this: the
 * backend validates such dates against its own `Local::now().date_naive()`,
 * so a UTC "tomorrow" default would get rejected as a future date (or,
 * for a fixed cost, silently miss today's price calculation) during
 * exactly that window. */
export function localTodayIso(): string {
  const d = new Date();
  const month = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${d.getFullYear()}-${month}-${day}`;
}

/** Renders a backend UTC timestamp (e.g. stock_movements.created_at,
 * "2026-12-16T14:03:22.123Z") in the viewer's local time and pt-BR
 * format — display-only, same caveat as `formatCurrency`. Showing the
 * raw UTC string would read three hours ahead for a Brazil-based user
 * and in the wrong format besides. */
export function formatDateTime(utcTimestamp: string): string {
  const parsed = new Date(utcTimestamp);
  if (Number.isNaN(parsed.getTime())) return utcTimestamp;
  return parsed.toLocaleString("pt-BR");
}

/** Renders a backend date-only string ("2026-12-16", no time component)
 * as "16/12/2026". Deliberately does NOT go through `Date` — a date-only
 * string parses as UTC midnight, and formatting that in a negative-UTC
 * timezone (Brazil, UTC-3) rolls it back to the previous day. This value
 * has no time component to convert in the first place, so it's just a
 * field reorder. */
export function formatDate(isoDate: string): string {
  const match = /^(\d{4})-(\d{2})-(\d{2})/.exec(isoDate);
  if (!match) return isoDate;
  const [, year, month, day] = match;
  return `${day}/${month}/${year}`;
}

/** The mirror of `toInputDecimal`: parses a value the user typed (comma
 * decimal, plain dot decimal, or a fully-grouped pt-BR amount like
 * "1.234,56") into a `number`, for client-side preview math only — e.g. a
 * cart line's running subtotal. The string the user actually typed is
 * still what's sent to a command; this never replaces that; a command
 * rejection still comes from the backend's own `parse_user_input`, which
 * this only mirrors closely enough that the preview doesn't disagree with
 * it. `Number("1,5")` is `NaN` (comma isn't a JS decimal separator), which
 * would otherwise make a mid-sale weight entry silently price as R$0,00
 * instead of surfacing as invalid. Returns `null` (never `NaN`) on
 * anything unparseable, including the same bare-dot/three-digit ambiguity
 * `parse_user_input` rejects (e.g. "1.234" — thousands grouping or a
 * fraction?), so a caller can show "quantidade inválida" instead of
 * silently computing a zero. */
function normalizeDecimalInput(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;

  let normalized: string;
  if (trimmed.includes(",")) {
    // Comma is the decimal separator; a dot present alongside it is
    // thousands grouping (e.g. "1.234,56") and gets stripped.
    normalized = trimmed.replace(/\./g, "").replace(",", ".");
  } else if (trimmed.includes(".")) {
    const [integerPart, fractionPart = ""] = trimmed.split(".");
    const isAmbiguousThousands =
      fractionPart.length === 3 && integerPart !== "" && integerPart !== "0" && integerPart !== "-0";
    if (isAmbiguousThousands) return null;
    normalized = trimmed;
  } else {
    normalized = trimmed;
  }

  if (!/^-?\d+(\.\d+)?$/.test(normalized)) return null;
  return normalized;
}

export function parseInputDecimal(raw: string): number | null {
  const normalized = normalizeDecimalInput(raw);
  if (normalized === null) return null;
  const value = Number(normalized);
  return Number.isNaN(value) ? null : value;
}

/** `{ "12.90" -> { value: 1290n, scale: 2 } }` — an exact, float-free
 * representation of a (non-negative) decimal string: all its digits as a
 * `BigInt`, plus how many of them are after the decimal point. */
function toFixedPointBigInt(normalized: string): { value: bigint; scale: number } {
  const [integerPart, fractionPart = ""] = normalized.split(".");
  const digits = integerPart + fractionPart || "0";
  return { value: BigInt(digits), scale: fractionPart.length };
}

/** Multiplies a price and a quantity — both decimal strings, as typed or
 * as the backend sent them — into an exact total in integer cents,
 * rounded half away from zero (matching `sale::finalize_sale`'s own
 * `MidpointAwayFromZero`). Returns `null` if either string doesn't parse
 * as a plain non-negative decimal (via the same rules as
 * `parseInputDecimal`).
 *
 * This deliberately never multiplies as floats. `Number(priceStr) *
 * Number(qtyStr)` looks equivalent but isn't: float64 can't represent
 * most decimal fractions exactly, so e.g. 12.90 * 0.350 is actually
 * stored as 4.5149999999999997, not 4.515 — a plain `Math.round(... *
 * 100) / 100` on that value rounds to R$4,51 while the backend (which
 * multiplies exact `rust_decimal` values) charges R$4,52. Scaling each
 * input to an integer first and multiplying as `BigInt` keeps the product
 * exact no matter how many decimal places either side has. */
export function lineTotalCents(priceStr: string, qtyStr: string): bigint | null {
  const priceNorm = normalizeDecimalInput(priceStr);
  const qtyNorm = normalizeDecimalInput(qtyStr);
  if (priceNorm === null || qtyNorm === null) return null;
  if (priceNorm.startsWith("-") || qtyNorm.startsWith("-")) return null;

  const price = toFixedPointBigInt(priceNorm);
  const qty = toFixedPointBigInt(qtyNorm);
  const product = price.value * qty.value;
  const totalScale = price.scale + qty.scale;

  if (totalScale === 2) return product;
  if (totalScale < 2) return product * 10n ** BigInt(2 - totalScale);

  // Rounds n/divisor to the nearest integer, ties away from zero — exact
  // for non-negative integers, which `product` and `divisor` always are
  // here (both inputs were rejected above if negative).
  const divisor = 10n ** BigInt(totalScale - 2);
  return (product + divisor / 2n) / divisor;
}
