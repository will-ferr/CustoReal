import { invoke } from "@tauri-apps/api/core";

import type {
  AdjustInventoryInput,
  AppError,
  BackupInfo,
  FixedCost,
  Item,
  ItemLot,
  ItemType,
  NewFixedCostInput,
  NewItemInput,
  NewSaleInput,
  PaymentMethod,
  PriceCalculation,
  PricingParameters,
  ReceivePurchaseInput,
  Role,
  SaleOrderSummary,
  SaleReceipt,
  SetPricingParametersInput,
  StockMovement,
  Unit,
  UpdateItemInput,
  User,
} from "../types";

/** Wraps a rejected Tauri command's payload — already the serialized
 * `AppError` shape from the backend — so call sites can catch one typed
 * error instead of an untyped rejection reason. */
export class CommandError extends Error {
  constructor(public readonly appError: AppError) {
    super(appError.message ?? appError.code);
    this.name = "CommandError";
  }
}

function isAppError(value: unknown): value is AppError {
  return typeof value === "object" && value !== null && "code" in value;
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (err) {
    // Every command we wrote rejects with our own serialized AppError —
    // but Tauri's IPC can also reject with a plain string (an unknown
    // command name, a failure to deserialize the arguments) that never
    // went through our `From<DomainError> for AppError`. Treat anything
    // that isn't recognizably an AppError as an opaque internal failure
    // instead of blindly casting it and ending up with a CommandError
    // whose `.appError.message` is silently `undefined`.
    throw new CommandError(isAppError(err) ? err : { code: "Internal", message: null });
  }
}

/** Thin, typed wrappers around every `#[tauri::command]` the backend
 * exposes — one place that knows the command names and argument shapes, so
 * the rest of the frontend never calls `invoke` directly. */
export const api = {
  login: (username: string, password: string) => call<User>("login", { username, password }),
  logout: () => call<void>("logout"),
  currentUser: () => call<User | null>("current_user"),
  needsBootstrap: () => call<boolean>("needs_bootstrap"),
  bootstrapOwner: (username: string, password: string) =>
    call<User>("bootstrap_owner", { username, password }),
  createUser: (username: string, password: string, role: Role) =>
    call<void>("create_user", { username, password, role }),
  listUnits: () => call<Unit[]>("list_units"),
  listItems: (itemType?: ItemType) => call<Item[]>("list_items", { itemType: itemType ?? null }),
  createItem: (payload: NewItemInput) => call<Item>("create_item", { payload }),
  updateItem: (itemId: string, payload: UpdateItemInput) =>
    call<void>("update_item", { itemId, payload }),
  setItemActive: (itemId: string, active: boolean) =>
    call<void>("set_item_active", { itemId, active }),
  listPaymentMethods: () => call<PaymentMethod[]>("list_payment_methods"),
  listFixedCosts: () => call<FixedCost[]>("list_fixed_costs"),
  createFixedCost: (payload: NewFixedCostInput) => call<void>("create_fixed_cost", { payload }),
  setFixedCostActive: (fixedCostId: string, active: boolean) =>
    call<void>("set_fixed_cost_active", { fixedCostId, active }),
  getPricingParameters: () => call<PricingParameters | null>("get_pricing_parameters"),
  setPricingParameters: (payload: SetPricingParametersInput) =>
    call<void>("set_pricing_parameters", { payload }),
  calculatePrice: (itemId: string) => call<PriceCalculation>("calculate_price", { itemId }),
  overrideItemPrice: (itemId: string, newPrice: string, reason: string) =>
    call<void>("override_item_price", { itemId, newPrice, reason }),
  listLowStockItems: () => call<Item[]>("list_low_stock_items"),
  receivePurchase: (payload: ReceivePurchaseInput) => call<void>("receive_purchase", { payload }),
  adjustInventory: (payload: AdjustInventoryInput) => call<void>("adjust_inventory", { payload }),
  listStockMovements: (itemId: string) =>
    call<StockMovement[]>("list_stock_movements", { itemId }),
  listOpenLots: (itemId: string) => call<ItemLot[]>("list_open_lots", { itemId }),
  findItemByBarcode: (barcode: string) => call<Item | null>("find_item_by_barcode", { barcode }),
  finalizeSale: (payload: NewSaleInput) => call<SaleReceipt>("finalize_sale", { payload }),
  cancelSale: (orderId: string, reason: string) =>
    call<void>("cancel_sale", { orderId, reason }),
  listRecentSales: () => call<SaleOrderSummary[]>("list_recent_sales"),
  createBackup: () => call<BackupInfo>("create_backup"),
  listBackups: () => call<BackupInfo[]>("list_backups"),
  listRestoreSafetyCopies: () => call<BackupInfo[]>("list_restore_safety_copies"),
  restoreBackup: (fileName: string, fromSafetyCopy: boolean) =>
    call<void>("restore_backup", { fileName, fromSafetyCopy }),
  takeRestoreNotice: () => call<string | null>("take_restore_notice"),
};
