import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  formatCurrency,
  formatDate,
  formatDateTime,
  formatFileSize,
  formatQuantity,
  lineTotalCents,
  localTodayIso,
  parseInputDecimal,
  toInputDecimal,
} from "./format";

describe("formatCurrency", () => {
  it("renders a plain decimal string as BRL", () => {
    expect(formatCurrency("12.5")).toBe("R$ 12,50");
  });

  it("falls back to the raw string instead of showing NaN", () => {
    expect(formatCurrency("not-a-number")).toBe("not-a-number");
  });
});

describe("formatFileSize", () => {
  it("shows bytes with no decimal places", () => {
    expect(formatFileSize(0)).toBe("0 B");
    expect(formatFileSize(512)).toBe("512 B");
  });

  it("switches units at each 1024 boundary", () => {
    expect(formatFileSize(1024)).toBe("1 KB");
    expect(formatFileSize(1024 * 1024)).toBe("1 MB");
    expect(formatFileSize(1024 * 1024 * 1024)).toBe("1 GB");
  });

  it("shows one decimal place once it's scaled past bytes", () => {
    expect(formatFileSize(1536)).toBe("1,5 KB");
  });

  it("never scales past GB", () => {
    expect(formatFileSize(1024 * 1024 * 1024 * 1024)).toBe("1.024 GB");
  });
});

describe("formatQuantity", () => {
  it("renders with up to 3 fraction digits", () => {
    expect(formatQuantity("2.125")).toBe("2,125");
  });

  it("falls back to the raw string instead of showing NaN", () => {
    expect(formatQuantity("garbage")).toBe("garbage");
  });
});

describe("toInputDecimal", () => {
  it("replaces a dot with a comma", () => {
    expect(toInputDecimal("12.50")).toBe("12,50");
  });

  it("leaves a value with no dot untouched", () => {
    expect(toInputDecimal("12")).toBe("12");
  });
});

describe("localTodayIso", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("formats the local date as YYYY-MM-DD, zero-padded", () => {
    vi.setSystemTime(new Date(2026, 0, 5, 23, 0, 0)); // Jan 5th, local time
    expect(localTodayIso()).toBe("2026-01-05");
  });

  it("uses the local date, not the UTC one", () => {
    // 2026-03-01T01:30 local, in a UTC-3 timezone, is still 2026-02-28 UTC
    // — if this ever read UTC instead of local fields it would answer the
    // 28th instead of the 1st.
    vi.setSystemTime(new Date(2026, 2, 1, 1, 30, 0));
    expect(localTodayIso()).toBe("2026-03-01");
  });
});

describe("formatDateTime", () => {
  it("parses a valid UTC timestamp without throwing", () => {
    const result = formatDateTime("2026-12-16T14:03:22.123Z");
    expect(result.length).toBeGreaterThan(0);
    expect(result).not.toBe("2026-12-16T14:03:22.123Z");
  });

  it("falls back to the raw string for something unparseable", () => {
    expect(formatDateTime("not-a-timestamp")).toBe("not-a-timestamp");
  });
});

describe("formatDate", () => {
  it("reorders an ISO date to DD/MM/YYYY", () => {
    expect(formatDate("2026-12-16")).toBe("16/12/2026");
  });

  it("ignores a time component if present", () => {
    expect(formatDate("2026-12-16T00:00:00.000Z")).toBe("16/12/2026");
  });

  it("falls back to the raw string for something unparseable", () => {
    expect(formatDate("not-a-date")).toBe("not-a-date");
  });
});

describe("parseInputDecimal", () => {
  it("accepts a comma decimal", () => {
    expect(parseInputDecimal("12,5")).toBe(12.5);
  });

  it("accepts a plain dot decimal", () => {
    expect(parseInputDecimal("12.5")).toBe(12.5);
  });

  it("accepts a fully-grouped pt-BR amount", () => {
    expect(parseInputDecimal("1.234,56")).toBe(1234.56);
  });

  it("accepts a small fraction with a zero integer part", () => {
    expect(parseInputDecimal("0.125")).toBe(0.125);
  });

  it("rejects an ambiguous bare-dot grouped amount", () => {
    expect(parseInputDecimal("1.234")).toBeNull();
  });

  it("rejects garbage", () => {
    expect(parseInputDecimal("abc")).toBeNull();
  });

  it("rejects an empty or whitespace-only string", () => {
    expect(parseInputDecimal("")).toBeNull();
    expect(parseInputDecimal("   ")).toBeNull();
  });
});

describe("lineTotalCents", () => {
  it("multiplies exactly instead of through imprecise floats", () => {
    // Number(12.90) * Number(0.350) is 4.5149999999999997 in IEEE-754,
    // which Math.round(...*100)/100 would round down to 451 — the exact
    // product is 4.515, which rounds (away from zero) to 452.
    expect(lineTotalCents("12.90", "0.350")).toBe(452n);
  });

  it("rounds a genuine tie away from zero, not to even", () => {
    // 1 * 4.525 = 4.525 exactly; ties-to-even (Decimal's and
    // Math.round's own default-adjacent behavior) would pick 4.52, but
    // commercial rounding (matching the backend's MidpointAwayFromZero)
    // must pick 4.53. Written as "4,525" (comma), not "4.525": the bare
    // dot form is exactly the 3-decimal-digit case normalizeDecimalInput
    // rejects as an ambiguous thousands grouping (see the "returns null
    // for an ambiguous thousands-grouped price" case below) — a real
    // tie needs the unambiguous comma form here instead.
    expect(lineTotalCents("1", "4,525")).toBe(453n);
  });

  it("handles a half-cent tie the same way", () => {
    expect(lineTotalCents("0.01", "0.5")).toBe(1n);
  });

  it("accepts a backend-sourced price with 3 decimal places via toInputDecimal", () => {
    // "12.555" is ambiguous as *typed* user input (a bare dot with 3
    // digits), but never ambiguous when it's a dot-decimal string the
    // backend itself produced — the comma form is what a caller must pass.
    expect(lineTotalCents("12,555", "1")).toBe(1256n);
  });

  it("returns null for an ambiguous thousands-grouped price", () => {
    expect(lineTotalCents("1.234", "1")).toBeNull();
  });

  it("returns null for a negative price or quantity", () => {
    expect(lineTotalCents("-1", "1")).toBeNull();
    expect(lineTotalCents("1", "-1")).toBeNull();
  });

  it("returns null for unparseable input", () => {
    expect(lineTotalCents("abc", "1")).toBeNull();
  });
});
