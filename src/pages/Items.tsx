import { useCallback, useEffect, useState } from "react";

import { api, CommandError } from "../lib/api";
import { formatCurrency, formatQuantity, toInputDecimal } from "../lib/format";
import {
  errorMessage,
  ITEM_TYPE_LABELS,
  type Item,
  type ItemType,
  type NewItemInput,
  type PriceCalculation,
  type Unit,
  type UpdateItemInput,
} from "../types";

interface FormState {
  name: string;
  sku: string;
  barcode: string;
  itemType: ItemType;
  unitId: string;
  trackStock: boolean;
  allowNegativeStock: boolean;
  minStockQty: string;
}

const EMPTY_FORM: FormState = {
  name: "",
  sku: "",
  barcode: "",
  itemType: "revenda",
  unitId: "",
  trackStock: true,
  allowNegativeStock: false,
  minStockQty: "0",
};

const ITEM_TYPES = Object.keys(ITEM_TYPE_LABELS) as ItemType[];

function messageFor(err: unknown): string {
  return err instanceof CommandError ? errorMessage(err.appError) : "Erro inesperado.";
}

interface ItemsProps {
  /** Whether the logged-in session can see cost/margin data — mirrors the
   * backend's Action::ViewFinancialReports allowance (see
   * types.ts::canViewFinancials). Gates only whether the "Calcular preço"
   * button/panel is shown here; the command itself checks again
   * regardless. */
  canViewFinancials: boolean;
}

export function Items({ canViewFinancials }: ItemsProps) {
  const [units, setUnits] = useState<Unit[]>([]);
  const [items, setItems] = useState<Item[]>([]);
  const [filter, setFilter] = useState<ItemType | "todos">("todos");
  const [loading, setLoading] = useState(true);
  const [listError, setListError] = useState<string | null>(null);

  // "new" is a sentinel distinct from any real item id; null means the
  // form panel is closed.
  const [editingId, setEditingId] = useState<string | "new" | null>(null);
  const [form, setForm] = useState<FormState>(EMPTY_FORM);
  const [formError, setFormError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const [calculatingItem, setCalculatingItem] = useState<Item | null>(null);
  const [calculation, setCalculation] = useState<PriceCalculation | null>(null);
  const [calcError, setCalcError] = useState<string | null>(null);
  const [calculating, setCalculating] = useState(false);
  const [applyReason, setApplyReason] = useState("");
  const [applying, setApplying] = useState(false);
  const [applyError, setApplyError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setListError(null);
    try {
      const [unitsResult, itemsResult] = await Promise.all([
        api.listUnits(),
        api.listItems(filter === "todos" ? undefined : filter),
      ]);
      setUnits(unitsResult);
      setItems(itemsResult);
    } catch (err) {
      setListError(messageFor(err));
    } finally {
      setLoading(false);
    }
  }, [filter]);

  useEffect(() => {
    void load();
  }, [load]);

  function startCreate() {
    setForm({ ...EMPTY_FORM, unitId: units[0] ? String(units[0].id) : "" });
    setFormError(null);
    setEditingId("new");
  }

  function startEdit(item: Item) {
    setForm({
      name: item.name,
      sku: item.sku ?? "",
      barcode: item.barcode ?? "",
      itemType: item.itemType,
      unitId: String(item.unitId),
      trackStock: item.trackStock,
      allowNegativeStock: item.allowNegativeStock,
      minStockQty: toInputDecimal(item.minStockQty),
    });
    setFormError(null);
    setEditingId(item.id);
  }

  async function submitForm(event: React.FormEvent) {
    event.preventDefault();
    setFormError(null);
    setSubmitting(true);
    try {
      if (editingId === "new") {
        const payload: NewItemInput = {
          name: form.name,
          sku: form.sku || null,
          barcode: form.barcode || null,
          itemType: form.itemType,
          unitId: Number(form.unitId),
          trackStock: form.trackStock,
          allowNegativeStock: form.allowNegativeStock,
          minStockQty: form.minStockQty,
        };
        await api.createItem(payload);
      } else if (editingId) {
        const payload: UpdateItemInput = {
          name: form.name,
          sku: form.sku || null,
          barcode: form.barcode || null,
          minStockQty: form.minStockQty,
          trackStock: form.trackStock,
          allowNegativeStock: form.allowNegativeStock,
        };
        await api.updateItem(editingId, payload);
      }
      setEditingId(null);
      await load();
    } catch (err) {
      setFormError(messageFor(err));
    } finally {
      setSubmitting(false);
    }
  }

  async function toggleActive(item: Item) {
    try {
      await api.setItemActive(item.id, !item.active);
      await load();
    } catch (err) {
      setListError(messageFor(err));
    }
  }

  function unitCode(unitId: number): string {
    return units.find((u) => u.id === unitId)?.code ?? "?";
  }

  async function startCalculate(item: Item) {
    setCalculatingItem(item);
    setCalculation(null);
    setCalcError(null);
    setApplyError(null);
    setApplyReason("");
    setCalculating(true);
    try {
      setCalculation(await api.calculatePrice(item.id));
    } catch (err) {
      setCalcError(messageFor(err));
    } finally {
      setCalculating(false);
    }
  }

  function closeCalculator() {
    setCalculatingItem(null);
    setCalculation(null);
  }

  async function applyRecommendedPrice() {
    if (!calculatingItem || !calculation) return;
    setApplyError(null);
    if (!applyReason.trim()) {
      setApplyError("Informe o motivo do ajuste de preço.");
      return;
    }
    setApplying(true);
    try {
      await api.overrideItemPrice(
        calculatingItem.id,
        toInputDecimal(calculation.recommendedPrice),
        applyReason,
      );
      closeCalculator();
      await load();
    } catch (err) {
      setApplyError(messageFor(err));
    } finally {
      setApplying(false);
    }
  }

  return (
    <div>
      <div className="items-toolbar">
        <h2>Produtos e insumos</h2>
        <div className="items-toolbar-actions">
          <select value={filter} onChange={(e) => setFilter(e.target.value as ItemType | "todos")}>
            <option value="todos">Todos os tipos</option>
            {ITEM_TYPES.map((type) => (
              <option key={type} value={type}>
                {ITEM_TYPE_LABELS[type]}
              </option>
            ))}
          </select>
          <button className="primary" onClick={startCreate}>
            Novo item
          </button>
        </div>
      </div>

      {listError && <div className="error-message">{listError}</div>}

      {editingId && (
        <form className="item-form" onSubmit={(e) => void submitForm(e)}>
          <h3>{editingId === "new" ? "Novo item" : "Editar item"}</h3>
          {formError && <div className="error-message">{formError}</div>}

          <div className="field-row">
            <div className="field">
              <label htmlFor="item-name">Nome</label>
              <input
                id="item-name"
                value={form.name}
                onChange={(e) => setForm({ ...form, name: e.target.value })}
                required
                autoFocus
              />
            </div>
            {editingId === "new" && (
              <div className="field">
                <label htmlFor="item-type">Tipo</label>
                <select
                  id="item-type"
                  value={form.itemType}
                  onChange={(e) => setForm({ ...form, itemType: e.target.value as ItemType })}
                >
                  {ITEM_TYPES.map((type) => (
                    <option key={type} value={type}>
                      {ITEM_TYPE_LABELS[type]}
                    </option>
                  ))}
                </select>
              </div>
            )}
          </div>

          <div className="field-row">
            <div className="field">
              <label htmlFor="item-sku">SKU (opcional)</label>
              <input id="item-sku" value={form.sku} onChange={(e) => setForm({ ...form, sku: e.target.value })} />
            </div>
            <div className="field">
              <label htmlFor="item-barcode">Código de barras (opcional)</label>
              <input
                id="item-barcode"
                value={form.barcode}
                onChange={(e) => setForm({ ...form, barcode: e.target.value })}
              />
            </div>
          </div>

          <div className="field-row">
            {editingId === "new" && (
              <div className="field">
                <label htmlFor="item-unit">Unidade</label>
                <select
                  id="item-unit"
                  value={form.unitId}
                  onChange={(e) => setForm({ ...form, unitId: e.target.value })}
                  required
                >
                  <option value="" disabled>
                    Selecione
                  </option>
                  {units.map((u) => (
                    <option key={u.id} value={u.id}>
                      {u.code} — {u.description}
                    </option>
                  ))}
                </select>
              </div>
            )}
            <div className="field">
              <label htmlFor="item-min-stock">Estoque mínimo</label>
              <input
                id="item-min-stock"
                value={form.minStockQty}
                onChange={(e) => setForm({ ...form, minStockQty: e.target.value })}
                inputMode="decimal"
              />
            </div>
          </div>

          <div className="field-row checkbox-row">
            <label>
              <input
                type="checkbox"
                checked={form.trackStock}
                onChange={(e) => setForm({ ...form, trackStock: e.target.checked })}
              />{" "}
              Controla estoque
            </label>
            <label>
              <input
                type="checkbox"
                checked={form.allowNegativeStock}
                onChange={(e) => setForm({ ...form, allowNegativeStock: e.target.checked })}
              />{" "}
              Permite estoque negativo
            </label>
          </div>

          <div className="form-actions">
            <button type="button" className="link" onClick={() => setEditingId(null)}>
              Cancelar
            </button>
            <button type="submit" className="primary" disabled={submitting}>
              {submitting ? "Salvando..." : "Salvar"}
            </button>
          </div>
        </form>
      )}

      {calculatingItem && (
        <div className="item-form">
          <h3>Preço recomendado — {calculatingItem.name}</h3>

          {calculating && <p>Calculando...</p>}
          {calcError && <div className="error-message">{calcError}</div>}

          {calculation && (
            <>
              <table className="calc-breakdown">
                <tbody>
                  <tr>
                    <td>Custo direto</td>
                    <td>{formatCurrency(calculation.directUnitCost)}</td>
                  </tr>
                  <tr>
                    <td>Perda/quebra</td>
                    <td>{formatCurrency(calculation.lossCost)}</td>
                  </tr>
                  <tr>
                    <td>Custo fixo rateado</td>
                    <td>{formatCurrency(calculation.fixedCostAllocated)}</td>
                  </tr>
                  <tr className="calc-highlight">
                    <td>Preço recomendado</td>
                    <td>{formatCurrency(calculation.recommendedPrice)}</td>
                  </tr>
                  <tr>
                    <td>Preço praticado</td>
                    <td>{formatCurrency(calculation.practicedPrice)}</td>
                  </tr>
                  <tr>
                    <td>Margem real (preço praticado)</td>
                    <td>
                      {calculation.realMarginPercent === null
                        ? "— (preço ainda não definido)"
                        : `${formatQuantity(calculation.realMarginPercent)}%`}
                    </td>
                  </tr>
                </tbody>
              </table>

              {calculation.warnings.length > 0 && (
                <div className="error-message">
                  {calculation.warnings.map((warning) => (
                    <p key={warning}>{warning}</p>
                  ))}
                </div>
              )}

              {applyError && <div className="error-message">{applyError}</div>}

              <div className="field-row">
                <div className="field">
                  <label htmlFor="apply-reason">Motivo do ajuste (para o histórico)</label>
                  <input
                    id="apply-reason"
                    value={applyReason}
                    onChange={(e) => setApplyReason(e.target.value)}
                    placeholder="ex.: ajuste conforme custo recalculado"
                  />
                </div>
              </div>
            </>
          )}

          <div className="form-actions">
            <button type="button" className="link" onClick={closeCalculator}>
              Fechar
            </button>
            {calculation && (
              <button
                type="button"
                className="primary"
                disabled={applying}
                onClick={() => void applyRecommendedPrice()}
              >
                {applying ? "Aplicando..." : "Aplicar preço recomendado"}
              </button>
            )}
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
              <th>Tipo</th>
              <th>Unidade</th>
              <th>Estoque</th>
              <th>Preço</th>
              <th>Status</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {items.map((item) => (
              <tr key={item.id} className={item.active ? undefined : "inactive-row"}>
                <td>{item.name}</td>
                <td>{ITEM_TYPE_LABELS[item.itemType]}</td>
                <td>{unitCode(item.unitId)}</td>
                <td>{item.trackStock ? formatQuantity(item.currentStockQty) : "—"}</td>
                <td>{formatCurrency(item.salePrice)}</td>
                <td>{item.active ? "Ativo" : "Inativo"}</td>
                <td className="row-actions">
                  <button className="link" onClick={() => startEdit(item)}>
                    Editar
                  </button>
                  <button className="link" onClick={() => void toggleActive(item)}>
                    {item.active ? "Desativar" : "Reativar"}
                  </button>
                  {canViewFinancials && (
                    <button className="link" onClick={() => void startCalculate(item)}>
                      Calcular preço
                    </button>
                  )}
                </td>
              </tr>
            ))}
            {items.length === 0 && (
              <tr>
                <td colSpan={7}>Nenhum item cadastrado.</td>
              </tr>
            )}
          </tbody>
        </table>
      )}
    </div>
  );
}
