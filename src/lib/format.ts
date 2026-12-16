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
