// Mirrors src-tauri/src/dto.rs::UserDto and src-tauri/src/error.rs::AppError.
// Keep these two files in sync by hand — there is no shared schema
// generation wired up (yet).

export type Role = "dono" | "gerente" | "caixa" | "estoque";

export interface User {
  id: string;
  username: string;
  role: Role;
}

/** Mirrors the backend's role matrix (crates/domain/src/auth/role.rs) for
 * the one thing the UI needs to decide on its own: whether to even show a
 * cost/margin-revealing control (a column, a "calcular preço" button) to
 * the current session. This is UI convenience only, never the actual
 * enforcement — every command that returns or acts on that data checks
 * the same permission again on the backend regardless of what this
 * returns, so a stale copy here can make the UI hide something it
 * shouldn't, or show a button that still gets denied on click, but can
 * never grant access on its own. Keep in sync with
 * Action::ViewFinancialReports's Dono/Gerente-only allowance by hand. */
export function canViewFinancials(role: Role): boolean {
  return role === "dono" || role === "gerente";
}

/** Same UI-convenience caveat as [[canViewFinancials]] — mirrors
 * Action::AdjustStockManually's Dono/Gerente-only allowance. A manual
 * stock adjustment always re-checks this on the backend regardless of
 * whether the button was shown. */
export function canAdjustStockManually(role: Role): boolean {
  return role === "dono" || role === "gerente";
}

/** Same UI-convenience caveat as [[canViewFinancials]] — mirrors
 * Action::CancelSale's Dono/Gerente-only allowance. Voiding a finalized
 * sale always re-checks this on the backend regardless of whether the
 * button was shown. */
export function canCancelSale(role: Role): boolean {
  return role === "dono" || role === "gerente";
}

/** Same UI-convenience caveat as [[canViewFinancials]] — mirrors
 * Action::ManageBackups's Dono/Gerente-only allowance. */
export function canManageBackups(role: Role): boolean {
  return role === "dono" || role === "gerente";
}

/** Same UI-convenience caveat as [[canViewFinancials]] — mirrors
 * Action::RestoreBackup's Dono-only allowance. Restoring always re-checks
 * this on the backend regardless of whether the button was shown. */
export function canRestoreBackup(role: Role): boolean {
  return role === "dono";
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

export interface PaymentMethod {
  id: number;
  name: string;
  feePercent: DecimalString;
  active: boolean;
}

export type FixedCostCategory = "aluguel" | "folha" | "energia" | "agua" | "servicos" | "outros";

export const FIXED_COST_CATEGORY_LABELS: Record<FixedCostCategory, string> = {
  aluguel: "Aluguel",
  folha: "Folha de pagamento",
  energia: "Energia",
  agua: "Água",
  servicos: "Serviços",
  outros: "Outros",
};

export interface FixedCost {
  id: string;
  name: string;
  category: FixedCostCategory;
  monthlyAmount: DecimalString;
  active: boolean;
  effectiveFrom: string;
  effectiveTo: string | null;
}

/** Mirrors src-tauri/src/commands/pricing.rs::NewFixedCostPayload. */
export interface NewFixedCostInput {
  name: string;
  category: FixedCostCategory;
  monthlyAmount: DecimalString;
  effectiveFrom: string;
}

export interface PricingParameters {
  id: string;
  taxPercent: DecimalString;
  defaultLossPercent: DecimalString;
  targetMarginPercent: DecimalString;
  estimatedMonthlySalesQty: DecimalString;
  defaultPaymentMethodId: number | null;
}

/** Mirrors src-tauri/src/commands/pricing.rs::SetPricingParametersPayload. */
export interface SetPricingParametersInput {
  taxPercent: DecimalString;
  defaultLossPercent: DecimalString;
  targetMarginPercent: DecimalString;
  estimatedMonthlySalesQty: DecimalString;
  defaultPaymentMethodId: number | null;
  effectiveFrom: string;
}

/** Mirrors src-tauri/src/commands/stock.rs::ReceivePurchasePayload. */
export interface ReceivePurchaseInput {
  itemId: string;
  quantity: DecimalString;
  unitCost: DecimalString;
  lotCode: string | null;
  expiryDate: string | null;
  note: string | null;
}

/** Mirrors src-tauri/src/commands/stock.rs::AdjustInventoryPayload. */
export interface AdjustInventoryInput {
  itemId: string;
  newQuantity: DecimalString;
  reason: string;
}

export type MovementType =
  | "entrada_compra"
  | "saida_venda"
  | "ajuste_positivo"
  | "ajuste_negativo"
  | "perda"
  | "producao_consumo"
  | "producao_entrada";

export const MOVEMENT_TYPE_LABELS: Record<MovementType, string> = {
  entrada_compra: "Entrada (compra)",
  saida_venda: "Saída (venda)",
  ajuste_positivo: "Ajuste positivo",
  ajuste_negativo: "Ajuste negativo",
  perda: "Perda",
  producao_consumo: "Consumo de produção",
  producao_entrada: "Entrada de produção",
};

export interface StockMovement {
  id: string;
  movementType: MovementType;
  quantity: DecimalString;
  /** `null` for a role without [[canViewFinancials]] — same redaction
   * rule as `Item.averageCost`. */
  unitCost: DecimalString | null;
  note: string | null;
  createdByUsername: string | null;
  createdAt: string;
}

export interface ItemLot {
  id: string;
  lotCode: string | null;
  expiryDate: string | null;
  quantity: DecimalString;
  unitCost: DecimalString | null;
}

export interface PriceCalculation {
  directUnitCost: DecimalString;
  lossCost: DecimalString;
  fixedCostAllocated: DecimalString;
  recommendedPrice: DecimalString;
  practicedPrice: DecimalString;
  /** `null` when the item has no practiced price yet — there is nothing
   * to simulate a margin against. */
  realMarginPercent: DecimalString | null;
  warnings: string[];
}

/** Mirrors src-tauri/src/commands/sale.rs::SaleLinePayload. */
export interface SaleLineInput {
  itemId: string;
  quantity: DecimalString;
}

/** Mirrors src-tauri/src/commands/sale.rs::NewSalePayload. */
export interface NewSaleInput {
  lines: SaleLineInput[];
  paymentMethodId: number | null;
}

export interface SaleReceiptLine {
  itemId: string;
  itemName: string;
  quantity: DecimalString;
  unitPrice: DecimalString;
  totalPrice: DecimalString;
}

export interface SaleReceipt {
  orderId: string;
  totalAmount: DecimalString;
  paymentMethodId: number | null;
  lines: SaleReceiptLine[];
}

export type SaleOrderStatus = "aberto" | "finalizado" | "cancelado";

export interface SaleOrderSummary {
  id: string;
  status: SaleOrderStatus;
  totalAmount: DecimalString;
  paymentMethodName: string | null;
  openedByUsername: string | null;
  openedAt: string;
}

/** Mirrors src-tauri/src/dto.rs::BackupInfoDto. */
export interface BackupInfo {
  fileName: string;
  createdAt: string;
  sizeBytes: number;
}
