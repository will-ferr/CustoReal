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

/** Same display-only caveat as `formatCurrency`, for a plain quantity
 * (stock counts, recipe amounts) rather than money. */
export function formatQuantity(value: DecimalString): string {
  const parsed = Number(value);
  if (Number.isNaN(parsed)) return value;
  return parsed.toLocaleString("pt-BR", { maximumFractionDigits: 3 });
}
