// Mirrors src-tauri/src/dto.rs::UserDto and src-tauri/src/error.rs::AppError.
// Keep these two files in sync by hand — there is no shared schema
// generation wired up (yet).

export type Role = "dono" | "gerente" | "caixa" | "estoque";

export interface User {
  id: string;
  username: string;
  role: Role;
}

// AppError serializes via serde's adjacently-tagged representation
// (#[serde(tag = "code", content = "message")]): every variant carries both
// keys, so a payload-less variant like NotAuthenticated still serializes
// with `message: null` rather than omitting the key.
export type AppError =
  | { code: "NotAuthenticated"; message: null }
  | { code: "PermissionDenied"; message: null }
  | { code: "InvalidCredentials"; message: null }
  | { code: "NotFound"; message: null }
  | { code: "Validation"; message: string }
  | { code: "Internal"; message: null };

export function errorMessage(error: AppError): string {
  switch (error.code) {
    case "NotAuthenticated":
      return "Sessão expirada. Faça login novamente.";
    case "PermissionDenied":
      return "Seu perfil não tem permissão para esta ação.";
    case "InvalidCredentials":
      return "Usuário ou senha inválidos.";
    case "NotFound":
      return "Registro não encontrado.";
    case "Validation":
      return error.message;
    case "Internal":
      return "Ocorreu um erro interno. Tente novamente.";
  }
}

/** Decimal values (money, quantities) always cross the IPC boundary as
 * plain strings — see src-tauri/src/dto.rs::money for why. This alias just
 * documents that at the call site; it is still a `string` to the compiler,
 * so nothing here ever gets parsed into a `number` for arithmetic. */
export type DecimalString = string;

export type ItemType = "insumo" | "revenda" | "fabricado";

export const ITEM_TYPE_LABELS: Record<ItemType, string> = {
  insumo: "Insumo",
  revenda: "Revenda",
  fabricado: "Fabricado",
};

export interface Unit {
  id: number;
  code: string;
  description: string;
  allowsFraction: boolean;
}

export interface Item {
  id: string;
  sku: string | null;
  barcode: string | null;
  name: string;
  itemType: ItemType;
  unitId: number;
  trackStock: boolean;
  allowNegativeStock: boolean;
  minStockQty: DecimalString;
  currentStockQty: DecimalString;
  /** `null` when the logged-in role can't see cost/margin data (Caixa,
   * Estoque) — the backend omits these entirely rather than sending a
   * real value the UI is merely told not to show. */
  averageCost: DecimalString | null;
  lastPurchaseCost: DecimalString | null;
  salePrice: DecimalString;
  active: boolean;
}

/** Mirrors src-tauri/src/commands/items.rs::NewItemPayload. */
export interface NewItemInput {
  sku: string | null;
  barcode: string | null;
  name: string;
  itemType: ItemType;
  unitId: number;
  trackStock: boolean;
  allowNegativeStock: boolean;
  minStockQty: DecimalString;
}

/** Mirrors src-tauri/src/commands/items.rs::UpdateItemPayload. */
export interface UpdateItemInput {
  name: string;
  sku: string | null;
  barcode: string | null;
  minStockQty: DecimalString;
  trackStock: boolean;
  allowNegativeStock: boolean;
}
