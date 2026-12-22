import { useCallback, useEffect, useState, type Dispatch, type SetStateAction } from "react";

import { api, CommandError } from "../lib/api";
import {
  formatCurrency,
  formatDateTime,
  formatQuantity,
  lineTotalCents,
  parseInputDecimal,
  toInputDecimal,
} from "../lib/format";
import {
  errorMessage,
  type Item,
  type PaymentMethod,
  type SaleOrderSummary,
  type SaleReceipt,
} from "../types";

function messageFor(err: unknown): string {
  return err instanceof CommandError ? errorMessage(err.appError) : "Erro inesperado.";
}

export interface CartLine {
  item: Item;
  quantity: string;
}

interface VendaProps {
  /** Whether this session can void a finalized sale — mirrors
   * Action::CancelSale (types.ts::canCancelSale). UI convenience only:
   * cancel_sale re-checks this on the backend regardless of whether the
   * button is shown. */
  canCancelSale: boolean;
  /** The cart and chosen payment method live in App, not here — a forced
   * re-login (15-minute idle session timeout) swaps the whole screen to
   * <Login>, unmounting this component, and a cashier mid-sale (a
   * customer standing there, items already scanned) must not lose that
   * work just because nobody touched a command for 15 minutes. See
   * App.tsx's own vendaCart/vendaPaymentMethodId state. */
  cart: CartLine[];
  onCartChange: Dispatch<SetStateAction<CartLine[]>>;
  paymentMethodId: string;
  onPaymentMethodIdChange: Dispatch<SetStateAction<string>>;
}

export function Venda({
  canCancelSale,
  cart,
  onCartChange: setCart,
  paymentMethodId,
  onPaymentMethodIdChange: setPaymentMethodId,
}: VendaProps) {
  const [items, setItems] = useState<Item[]>([]);
  const [paymentMethods, setPaymentMethods] = useState<PaymentMethod[]>([]);
  const [recentSales, setRecentSales] = useState<SaleOrderSummary[]>([]);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);

  const [barcode, setBarcode] = useState("");
  const [barcodeError, setBarcodeError] = useState<string | null>(null);
  const [manualItemId, setManualItemId] = useState("");

  const [finalizing, setFinalizing] = useState(false);
  const [finalizeError, setFinalizeError] = useState<string | null>(null);
  const [receipt, setReceipt] = useState<SaleReceipt | null>(null);

  const [cancelingOrderId, setCancelingOrderId] = useState<string | null>(null);
  const [cancelReason, setCancelReason] = useState("");
  const [cancelError, setCancelError] = useState<string | null>(null);
  const [canceling, setCanceling] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setLoadError(null);
    try {
      const [itemsResult, methodsResult, salesResult] = await Promise.all([
        api.listItems(),
        api.listPaymentMethods(),
        api.listRecentSales(),
      ]);
      setItems(itemsResult.filter((item) => item.active));
      setPaymentMethods(methodsResult.filter((method) => method.active));
      setRecentSales(salesResult);
    } catch (err) {
      setLoadError(messageFor(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  /** `null` means "can't price this line right now" — either the item has
   * no sale price set yet (ItemWithoutPrice on the backend) or the typed
   * quantity doesn't parse, distinct from a legitimate zero so the row can
   * show "—"/an error instead of a silently wrong R$ 0,00.
   *
   * Uses `lineTotalCents` rather than `Number(price) * Number(qty)`: a
   * float multiply can land a cent off from what finalize_sale actually
   * charges (12.90 * 0.350 is stored as 4.5149999999999997, not 4.515,
   * so a naive round lands on R$4,51 instead of R$4,52) — see
   * `lineTotalCents`'s own doc comment. `salePrice` is passed through
   * `toInputDecimal` first because it's a backend value, not user-typed
   * text — without that, a price with an unusual 3-decimal precision
   * (e.g. "12.555") would hit `lineTotalCents`'s ambiguous-thousands
   * rejection, which exists for literal user input, not an
   * already-known-to-be-a-decimal backend string. */
  function cartLineCents(line: CartLine): bigint | null {
    const price = parseInputDecimal(line.item.salePrice);
    if (price === null || price <= 0) return null;
    return lineTotalCents(toInputDecimal(line.item.salePrice), line.quantity);
  }

  function addToCart(item: Item): string | null {
    if (Number(item.salePrice) <= 0) {
      return `"${item.name}" ainda não tem preço de venda definido.`;
    }
    setCart((current) => {
      const existing = current.find((line) => line.item.id === item.id);
      if (existing) {
        const currentQty = parseInputDecimal(existing.quantity) ?? 0;
        return current.map((line) =>
          line.item.id === item.id ? { ...line, quantity: String(currentQty + 1) } : line,
        );
      }
      return [...current, { item, quantity: "1" }];
    });
    return null;
  }

  async function submitBarcode(event: React.FormEvent) {
    event.preventDefault();
    setBarcodeError(null);
    const code = barcode.trim();
    if (!code) return;
    try {
      const found = await api.findItemByBarcode(code);
      if (!found || !found.active) {
        setBarcodeError("Nenhum item ativo encontrado para esse código de barras.");
        return;
      }
      const rejection = addToCart(found);
      if (rejection) {
        setBarcodeError(rejection);
        return;
      }
      setBarcode("");
    } catch (err) {
      setBarcodeError(messageFor(err));
    }
  }

  function addManualItem() {
    const item = items.find((candidate) => candidate.id === manualItemId);
    if (!item) return;
    const rejection = addToCart(item);
    setBarcodeError(rejection);
    if (rejection) return;
    setManualItemId("");
  }

  function updateQuantity(itemId: string, quantity: string) {
    setCart((current) => current.map((line) => (line.item.id === itemId ? { ...line, quantity } : line)));
  }

  function removeLine(itemId: string) {
    setCart((current) => current.filter((line) => line.item.id !== itemId));
  }

  const cartHasInvalidLine = cart.some((line) => cartLineCents(line) === null);
  // Summed as exact integer cents (same order of operations as the
  // backend: round each line, then add), converted to a float only at
  // this last step for display — never for arithmetic.
  const cartTotalCents = cart.reduce((sum, line) => sum + (cartLineCents(line) ?? 0n), 0n);
  const cartTotal = Number(cartTotalCents) / 100;

  async function finalizeSale() {
    setFinalizeError(null);
    if (cart.length === 0) {
      setFinalizeError("Adicione ao menos um item à venda.");
      return;
    }
    if (cartHasInvalidLine) {
      setFinalizeError("Corrija as quantidades inválidas no carrinho antes de finalizar.");
      return;
    }
    setFinalizing(true);
    try {
      const result = await api.finalizeSale({
        lines: cart.map((line) => ({ itemId: line.item.id, quantity: line.quantity })),
        paymentMethodId: paymentMethodId ? Number(paymentMethodId) : null,
      });
      setReceipt(result);
      setCart([]);
      setPaymentMethodId("");
      await load();
    } catch (err) {
      setFinalizeError(messageFor(err));
    } finally {
      setFinalizing(false);
    }
  }

  function startCancel(orderId: string) {
    setCancelingOrderId(orderId);
    setCancelReason("");
    setCancelError(null);
  }

  async function submitCancel(event: React.FormEvent) {
    event.preventDefault();
    if (!cancelingOrderId) return;
    setCancelError(null);
    if (!cancelReason.trim()) {
      setCancelError("Informe o motivo do cancelamento.");
      return;
    }
    setCanceling(true);
    try {
      await api.cancelSale(cancelingOrderId, cancelReason);
      setCancelingOrderId(null);
      await load();
    } catch (err) {
      setCancelError(messageFor(err));
    } finally {
      setCanceling(false);
    }
  }

  return (
    <div>
      <div className="items-toolbar">
        <h2>Frente de venda</h2>
      </div>

      {loadError && <div className="error-message">{loadError}</div>}

      <section className="pricing-section">
        <form className="field-row" onSubmit={(e) => void submitBarcode(e)}>
          <div className="field">
            <label htmlFor="venda-barcode">Código de barras</label>
            <input
              id="venda-barcode"
              value={barcode}
              onChange={(e) => setBarcode(e.target.value)}
              placeholder="bipar ou digitar e pressionar Enter"
              autoFocus
            />
          </div>
          <div className="field">
            <label htmlFor="venda-manual-item">Ou escolher da lista</label>
            <select
              id="venda-manual-item"
              value={manualItemId}
              onChange={(e) => setManualItemId(e.target.value)}
            >
              <option value="">Selecione um item</option>
              {items.map((item) => (
                <option key={item.id} value={item.id} disabled={Number(item.salePrice) <= 0}>
                  {item.name} —{" "}
                  {Number(item.salePrice) <= 0 ? "sem preço definido" : formatCurrency(item.salePrice)}
                </option>
              ))}
            </select>
          </div>
          <div className="form-actions">
            <button type="button" className="link" onClick={addManualItem} disabled={!manualItemId}>
              Adicionar
            </button>
          </div>
        </form>
        {barcodeError && <div className="error-message">{barcodeError}</div>}
      </section>

      <section className="pricing-section">
        <h3>Carrinho</h3>
        {finalizeError && <div className="error-message">{finalizeError}</div>}

        <table className="items-table">
          <thead>
            <tr>
              <th>Item</th>
              <th>Quantidade</th>
              <th>Preço unitário</th>
              <th>Subtotal</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {cart.map((line) => {
              const cents = cartLineCents(line);
              return (
                <tr key={line.item.id}>
                  <td>{line.item.name}</td>
                  <td>
                    <input
                      value={line.quantity}
                      onChange={(e) => updateQuantity(line.item.id, e.target.value)}
                      inputMode="decimal"
                      style={{ width: "6rem" }}
                    />
                  </td>
                  <td>{formatCurrency(line.item.salePrice)}</td>
                  <td>
                    {cents === null ? (
                      <span className="text-danger">quantidade inválida</span>
                    ) : (
                      (Number(cents) / 100).toLocaleString("pt-BR", { style: "currency", currency: "BRL" })
                    )}
                  </td>
                  <td className="row-actions">
                    <button className="link" onClick={() => removeLine(line.item.id)}>
                      Remover
                    </button>
                  </td>
                </tr>
              );
            })}
            {cart.length === 0 && (
              <tr>
                <td colSpan={5}>Carrinho vazio — bipe um código de barras ou escolha um item.</td>
              </tr>
            )}
          </tbody>
        </table>

        <div className="field-row">
          <div className="field">
            <label htmlFor="venda-payment-method">Forma de pagamento (opcional)</label>
            <select
              id="venda-payment-method"
              value={paymentMethodId}
              onChange={(e) => setPaymentMethodId(e.target.value)}
            >
              <option value="">Não informar</option>
              {paymentMethods.map((method) => (
                <option key={method.id} value={method.id}>
                  {method.name}
                </option>
              ))}
            </select>
          </div>
        </div>

        <div className="form-actions">
          <strong>Total: {cartTotal.toLocaleString("pt-BR", { style: "currency", currency: "BRL" })}</strong>
          <button
            type="button"
            className="primary"
            disabled={finalizing || cart.length === 0 || cartHasInvalidLine}
            onClick={() => void finalizeSale()}
          >
            {finalizing ? "Finalizando..." : "Finalizar venda"}
          </button>
        </div>
      </section>

      {receipt && (
        <section className="pricing-section">
          <h3>Venda registrada</h3>
          <table className="calc-breakdown">
            <tbody>
              {receipt.lines.map((line) => (
                <tr key={line.itemId}>
                  <td>
                    {line.itemName} ({formatQuantity(line.quantity)})
                  </td>
                  <td>{formatCurrency(line.totalPrice)}</td>
                </tr>
              ))}
              <tr className="calc-highlight">
                <td>Total</td>
                <td>{formatCurrency(receipt.totalAmount)}</td>
              </tr>
            </tbody>
          </table>
          <div className="form-actions">
            <button type="button" className="link" onClick={() => setReceipt(null)}>
              Fechar
            </button>
          </div>
        </section>
      )}

      {cancelingOrderId && (
        <form className="item-form" onSubmit={(e) => void submitCancel(e)}>
          <h3>Cancelar venda</h3>
          {cancelError && <div className="error-message">{cancelError}</div>}
          <div className="field-row">
            <div className="field">
              <label htmlFor="cancel-reason">Motivo</label>
              <input
                id="cancel-reason"
                value={cancelReason}
                onChange={(e) => setCancelReason(e.target.value)}
                placeholder="ex.: cliente desistiu"
                autoFocus
              />
            </div>
          </div>
          <div className="form-actions">
            <button type="button" className="link" onClick={() => setCancelingOrderId(null)}>
              Voltar
            </button>
            <button type="submit" className="primary" disabled={canceling}>
              {canceling ? "Cancelando..." : "Confirmar cancelamento"}
            </button>
          </div>
        </form>
      )}

      <section className="pricing-section">
        <h3>Vendas recentes</h3>
        {loading ? (
          <p>Carregando...</p>
        ) : (
          <table className="items-table">
            <thead>
              <tr>
                <th>Quando</th>
                <th>Total</th>
                <th>Pagamento</th>
                <th>Operador</th>
                <th>Status</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {recentSales.map((sale) => (
                <tr key={sale.id} className={sale.status === "cancelado" ? "inactive-row" : undefined}>
                  <td>{formatDateTime(sale.openedAt)}</td>
                  <td>{formatCurrency(sale.totalAmount)}</td>
                  <td>{sale.paymentMethodName ?? "—"}</td>
                  <td>{sale.openedByUsername ?? "—"}</td>
                  <td>{sale.status}</td>
                  <td className="row-actions">
                    {canCancelSale && sale.status === "finalizado" && (
                      <button className="link" onClick={() => startCancel(sale.id)}>
                        Cancelar
                      </button>
                    )}
                  </td>
                </tr>
              ))}
              {recentSales.length === 0 && (
                <tr>
                  <td colSpan={6}>Nenhuma venda registrada ainda.</td>
                </tr>
              )}
            </tbody>
          </table>
        )}
      </section>
    </div>
  );
}
