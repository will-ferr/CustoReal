import { describe, expect, it } from "vitest";

import {
  canAdjustStockManually,
  canCancelSale,
  canManageBackups,
  canRestoreBackup,
  canViewFinancials,
  errorMessage,
  type Role,
} from "./types";

const ALL_ROLES: Role[] = ["dono", "gerente", "caixa", "estoque"];

// Mirrors crates/domain/src/auth/role.rs::Role::allows — these UI-only
// predicates must agree with the backend's actual permission matrix, or
// the UI hides a button someone is really allowed to use, or shows one
// that will just get denied on click. If the backend matrix ever changes,
// this test (and the functions it's testing) must change with it by hand.
const PREDICATES: Array<{ name: string; predicate: (role: Role) => boolean; allowedRoles: Role[] }> = [
  { name: "canViewFinancials", predicate: canViewFinancials, allowedRoles: ["dono", "gerente"] },
  { name: "canAdjustStockManually", predicate: canAdjustStockManually, allowedRoles: ["dono", "gerente"] },
  { name: "canCancelSale", predicate: canCancelSale, allowedRoles: ["dono", "gerente"] },
  { name: "canManageBackups", predicate: canManageBackups, allowedRoles: ["dono", "gerente"] },
  { name: "canRestoreBackup", predicate: canRestoreBackup, allowedRoles: ["dono"] },
];

describe("role predicates mirror the backend's Dono/Gerente-vs-operational split", () => {
  for (const { name, predicate, allowedRoles } of PREDICATES) {
    it(`${name} allows exactly ${allowedRoles.join(", ")}`, () => {
      for (const role of ALL_ROLES) {
        expect(predicate(role)).toBe(allowedRoles.includes(role));
      }
    });
  }
});

describe("errorMessage", () => {
  it("returns the Validation variant's own message verbatim", () => {
    expect(errorMessage({ code: "Validation", message: "quantidade inválida" })).toBe(
      "quantidade inválida",
    );
  });

  it("returns a fixed, safe message for every other code", () => {
    expect(errorMessage({ code: "NotAuthenticated", message: null })).toMatch(/sessão/i);
    expect(errorMessage({ code: "PermissionDenied", message: null })).toMatch(/permissão/i);
    expect(errorMessage({ code: "InvalidCredentials", message: null })).toMatch(/senha/i);
    expect(errorMessage({ code: "NotFound", message: null })).toMatch(/não encontrado/i);
    expect(errorMessage({ code: "Internal", message: null })).toMatch(/erro interno/i);
  });
});
