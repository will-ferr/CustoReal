import { useCallback, useEffect, useState } from "react";

import { api, CommandError } from "../lib/api";
import { formatCurrency, formatDate, formatDateTime, formatQuantity, toInputDecimal } from "../lib/format";
import {
  errorMessage,
  MOVEMENT_TYPE_LABELS,
  type Item,
  type ItemLot,
  type StockMovement,
  type Unit,
} from "../types";

function messageFor(err: unknown): string {
  return err instanceof CommandError ? errorMessage(err.appError) : "Erro inesperado.";
}

interface ReceiveForm {
  quantity: string;
  unitCost: string;
  lotCode: string;
  expiryDate: string;
  note: string;
}

const EMPTY_RECEIVE_FORM: ReceiveForm = {
  quantity: "0",
  unitCost: "0",
  lotCode: "",
  expiryDate: "",
  note: "",
};

interface AdjustForm {
  newQuantity: string;
  reason: string;
}

interface EstoqueProps {
  /** Whether this session can adjust stock by hand — mirrors
   * Action::AdjustStockManually (types.ts::canAdjustStockManually). UI
   * convenience only: `adjust_inventory` re-checks this on the backend
   * regardless of whether the button is shown. */
  canAdjustStockManually: boolean;
  /** Whether this session can see cost/margin data — gates the unit-cost
   * column in the purchase-entry form's own feedback and in the
   * movement/lot history, mirroring Action::ViewFinancialReports (the
   * backend DTOs redact the field either way; this only decides whether
   * the UI tries to show a column that would otherwise read "—"). */
  canViewFinancials: boolean;
}

export function Estoque({ canAdjustStockManually, canViewFinancials }: EstoqueProps) {
  const [units, setUnits] = useState<Unit[]>([]);
  const [items, setItems] = useState<Item[]>([]);
  const [lowStockIds, setLowStockIds] = useState<Set<string>>(new Set());
  const [loading, setLoading] = useState(true);
  const [listError, setListError] = useState<string | null>(null);
  const [onlyLowStock, setOnlyLowStock] = useState(false);

  const [receivingItem, setReceivingItem] = useState<Item | null>(null);
  const [receiveForm, setReceiveForm] = useState<ReceiveForm>(EMPTY_RECEIVE_FORM);
  const [receiveError, setReceiveError] = useState<string | null>(null);
  const [receiving, setReceiving] = useState(false);

  const [adjustingItem, setAdjustingItem] = useState<Item | null>(null);
  const [adjustForm, setAdjustForm] = useState<AdjustForm>({ newQuantity: "0", reason: "" });
  const [adjustError, setAdjustError] = useState<string | null>(null);
  const [adjusting, setAdjusting] = useState(false);

  const [historyItem, setHistoryItem] = useState<Item | null>(null);
  const [movements, setMovements] = useState<StockMovement[]>([]);
  const [lots, setLots] = useState<ItemLot[]>([]);
  const [historyError, setHistoryError] = useState<string | null>(null);
  const [historyLoading, setHistoryLoading] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setListError(null);
    try {
      const [unitsResult, itemsResult, lowStockResult] = await Promise.all([
        api.listUnits(),
        api.listItems(),
        api.listLowStockItems(),
      ]);
      setUnits(unitsResult);
      setItems(itemsResult.filter((item) => item.trackStock));
      setLowStockIds(new Set(lowStockResult.map((item) => item.id)));
    } catch (err) {
      setListError(messageFor(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  function unitCode(unitId: number): string {
    return units.find((u) => u.id === unitId)?.code ?? "?";
  }

  function unitAllowsFraction(unitId: number): boolean {
    return units.find((u) => u.id === unitId)?.allowsFraction ?? true;
  }

  function startReceive(item: Item) {
    setReceivingItem(item);
    setReceiveForm(EMPTY_RECEIVE_FORM);
    setReceiveError(null);
  }

  async function submitReceive(event: React.FormEvent) {
    event.preventDefault();
    if (!receivingItem) return;
    setReceiveError(null);
    setReceiving(true);
    try {
      await api.receivePurchase({
        itemId: receivingItem.id,
        quantity: receiveForm.quantity,
        unitCost: receiveForm.unitCost,
        lotCode: receiveForm.lotCode || null,
        expiryDate: receiveForm.expiryDate || null,
        note: receiveForm.note || null,
      });
      setReceivingItem(null);
      await load();
    } catch (err) {
      setReceiveError(messageFor(err));
    } finally {
      setReceiving(false);
    }
  }

  function startAdjust(item: Item) {
    setAdjustingItem(item);
    // A whole-units item can still carry a fractional balance internally
    // (e.g. half a loaf left over from a recipe sold in portions) even
    // though a *new* manual count must be a whole number — pre-filling
    // that fractional balance here would hand the user a value their own
    // unchanged submission gets rejected for. Leave it blank instead of
    // guessing a rounding direction for them.
    const prefill = unitAllowsFraction(item.unitId) ? toInputDecimal(item.currentStockQty) : "";
    setAdjustForm({ newQuantity: prefill, reason: "" });
    setAdjustError(null);
  }

  async function submitAdjust(event: React.FormEvent) {
    event.preventDefault();
    if (!adjustingItem) return;
    setAdjustError(null);
    setAdjusting(true);
    try {
      await api.adjustInventory({
        itemId: adjustingItem.id,
        newQuantity: adjustForm.newQuantity,
        reason: adjustForm.reason,
      });
      setAdjustingItem(null);
      await load();
    } catch (err) {
      setAdjustError(messageFor(err));
    } finally {
      setAdjusting(false);
    }
  }

  async function startHistory(item: Item) {
    setHistoryItem(item);
    setHistoryError(null);
    setHistoryLoading(true);
    try {
      const [movementsResult, lotsResult] = await Promise.all([
        api.listStockMovements(item.id),
        api.listOpenLots(item.id),
      ]);
      setMovements(movementsResult);
      setLots(lotsResult);
    } catch (err) {
      setHistoryError(messageFor(err));
    } finally {
      setHistoryLoading(false);
    }
  }

  function closeHistory() {
    setHistoryItem(null);
    setMovements([]);
    setLots([]);
  }

  const visibleItems = onlyLowStock ? items.filter((item) => lowStockIds.has(item.id)) : items;

  return (
    <div>
      <div className="items-toolbar">
        <h2>Estoque</h2>
        <div className="items-toolbar-actions">
          <label>
            <input
              type="checkbox"
              checked={onlyLowStock}
              onChange={(e) => setOnlyLowStock(e.target.checked)}
            />{" "}
            Mostrar só estoque baixo ({lowStockIds.size})
          </label>
        </div>
      </div>

      {listError && <div className="error-message">{listError}</div>}

      {receivingItem && (
        <form className="item-form" onSubmit={(e) => void submitReceive(e)}>
          <h3>Receber compra — {receivingItem.name}</h3>
          {receiveError && <div className="error-message">{receiveError}</div>}

          <div className="field-row">
            <div className="field">
              <label htmlFor="rcv-quantity">Quantidade ({unitCode(receivingItem.unitId)})</label>
              <input
                id="rcv-quantity"
                value={receiveForm.quantity}
                onChange={(e) => setReceiveForm({ ...receiveForm, quantity: e.target.value })}
                inputMode="decimal"
                autoFocus
              />
            </div>
            <div className="field">
              <label htmlFor="rcv-cost">Custo unitário (R$)</label>
              <input
                id="rcv-cost"
                value={receiveForm.unitCost}
                onChange={(e) => setReceiveForm({ ...receiveForm, unitCost: e.target.value })}
                inputMode="decimal"
              />
            </div>
          </div>

          <div className="field-row">
            <div className="field">
              <label htmlFor="rcv-lot">Lote (opcional)</label>
              <input
                id="rcv-lot"
                value={receiveForm.lotCode}
                onChange={(e) => setReceiveForm({ ...receiveForm, lotCode: e.target.value })}
              />
            </div>
            <div className="field">
              <label htmlFor="rcv-expiry">Validade (opcional)</label>
              <input
                id="rcv-expiry"
                type="date"
                value={receiveForm.expiryDate}
                onChange={(e) => setReceiveForm({ ...receiveForm, expiryDate: e.target.value })}
              />
            </div>
          </div>

          <div className="field-row">
            <div className="field">
              <label htmlFor="rcv-note">Observação (opcional)</label>
              <input
                id="rcv-note"
                value={receiveForm.note}
                onChange={(e) => setReceiveForm({ ...receiveForm, note: e.target.value })}
                placeholder="ex.: nota fiscal 12345"
              />
            </div>
          </div>

          <div className="form-actions">
            <button type="button" className="link" onClick={() => setReceivingItem(null)}>
              Cancelar
            </button>
            <button type="submit" className="primary" disabled={receiving}>
              {receiving ? "Registrando..." : "Registrar entrada"}
            </button>
          </div>
        </form>
      )}

      {adjustingItem && (
        <form className="item-form" onSubmit={(e) => void submitAdjust(e)}>
          <h3>Ajustar estoque — {adjustingItem.name}</h3>
          {adjustError && <div className="error-message">{adjustError}</div>}

          <div className="field-row">
            <div className="field">
              <label htmlFor="adj-quantity">Nova contagem ({unitCode(adjustingItem.unitId)})</label>
              <input
                id="adj-quantity"
                value={adjustForm.newQuantity}
                onChange={(e) => setAdjustForm({ ...adjustForm, newQuantity: e.target.value })}
                inputMode="decimal"
                autoFocus
              />
            </div>
            <div className="field">
              <label htmlFor="adj-reason">Motivo (para o histórico)</label>
              <input
                id="adj-reason"
                value={adjustForm.reason}
                onChange={(e) => setAdjustForm({ ...adjustForm, reason: e.target.value })}
                placeholder="ex.: contagem de inventário"
                required
              />
            </div>
          </div>

          <div className="form-actions">
            <button type="button" className="link" onClick={() => setAdjustingItem(null)}>
              Cancelar
            </button>
            <button type="submit" className="primary" disabled={adjusting}>
              {adjusting ? "Salvando..." : "Salvar ajuste"}
            </button>
          </div>
        </form>
      )}

      {historyItem && (
        <div className="item-form">
          <h3>Movimentações — {historyItem.name}</h3>
          {historyLoading && <p>Carregando...</p>}
          {historyError && <div className="error-message">{historyError}</div>}

          {!historyLoading && !historyError && (
            <>
              {lots.length > 0 && (
                <>
                  <h4>Lotes em aberto</h4>
                  <table className="items-table">
                    <thead>
                      <tr>
                        <th>Lote</th>
                        <th>Validade</th>
                        <th>Quantidade</th>
                        {canViewFinancials && <th>Custo unitário</th>}
                      </tr>
                    </thead>
                    <tbody>
                      {lots.map((lot) => (
                        <tr key={lot.id}>
                          <td>{lot.lotCode ?? "—"}</td>
                          <td>{lot.expiryDate ? formatDate(lot.expiryDate) : "—"}</td>
                          <td>{formatQuantity(lot.quantity)}</td>
                          {canViewFinancials && (
                            <td>{lot.unitCost ? formatCurrency(lot.unitCost) : "—"}</td>
                          )}
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </>
              )}

              <h4>Últimas movimentações</h4>
              <table className="items-table">
                <thead>
                  <tr>
                    <th>Quando</th>
                    <th>Tipo</th>
                    <th>Quantidade</th>
                    {canViewFinancials && <th>Custo unitário</th>}
                    <th>Responsável</th>
                    <th>Observação</th>
                  </tr>
                </thead>
                <tbody>
                  {movements.map((movement) => (
                    <tr key={movement.id}>
                      <td>{formatDateTime(movement.createdAt)}</td>
                      <td>{MOVEMENT_TYPE_LABELS[movement.movementType]}</td>
                      <td>{formatQuantity(movement.quantity)}</td>
                      {canViewFinancials && (
                        <td>{movement.unitCost ? formatCurrency(movement.unitCost) : "—"}</td>
                      )}
                      <td>{movement.createdByUsername ?? "—"}</td>
                      <td>{movement.note ?? "—"}</td>
                    </tr>
                  ))}
                  {movements.length === 0 && (
                    <tr>
                      <td colSpan={canViewFinancials ? 6 : 5}>Nenhuma movimentação registrada.</td>
                    </tr>
                  )}
                </tbody>
              </table>
            </>
          )}

          <div className="form-actions">
            <button type="button" className="link" onClick={closeHistory}>
              Fechar
            </button>
          </div>
        </div>
      )}

      {loading ? (
        <p>Carregando...</p>
      ) : (
        <table className="items-table">
          <thead>
            <tr>
              <th>Nome</th>
              <th>Unidade</th>
              <th>Estoque atual</th>
              <th>Estoque mínimo</th>
              <th>Status</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {visibleItems.map((item) => (
              <tr key={item.id} className={lowStockIds.has(item.id) ? "low-stock-row" : undefined}>
                <td>{item.name}</td>
                <td>{unitCode(item.unitId)}</td>
                <td>{formatQuantity(item.currentStockQty)}</td>
                <td>{formatQuantity(item.minStockQty)}</td>
                <td>{lowStockIds.has(item.id) ? "Estoque baixo" : "OK"}</td>
                <td className="row-actions">
                  <button className="link" onClick={() => startReceive(item)}>
                    Receber compra
                  </button>
                  {canAdjustStockManually && (
                    <button className="link" onClick={() => startAdjust(item)}>
                      Ajustar
                    </button>
                  )}
                  <button className="link" onClick={() => void startHistory(item)}>
                    Movimentações
                  </button>
                </td>
              </tr>
            ))}
            {visibleItems.length === 0 && (
              <tr>
                <td colSpan={6}>Nenhum item com controle de estoque.</td>
              </tr>
            )}
          </tbody>
        </table>
      )}
    </div>
  );
}
