import { useCallback, useEffect, useState } from "react";

import { api, CommandError } from "../lib/api";
import { formatCurrency, formatQuantity, toInputDecimal } from "../lib/format";
import {
  errorMessage,
  FIXED_COST_CATEGORY_LABELS,
  type FixedCost,
  type FixedCostCategory,
  type PaymentMethod,
  type PricingParameters,
} from "../types";

const FIXED_COST_CATEGORIES = Object.keys(FIXED_COST_CATEGORY_LABELS) as FixedCostCategory[];

function messageFor(err: unknown): string {
  return err instanceof CommandError ? errorMessage(err.appError) : "Erro inesperado.";
}

interface NewCostForm {
  name: string;
  category: FixedCostCategory;
  monthlyAmount: string;
  effectiveFrom: string;
}

function todayIso(): string {
  return new Date().toISOString().slice(0, 10);
}

const EMPTY_COST_FORM: NewCostForm = {
  name: "",
  category: "aluguel",
  monthlyAmount: "0",
  effectiveFrom: todayIso(),
};

interface ParamsForm {
  taxPercent: string;
  defaultLossPercent: string;
  targetMarginPercent: string;
  estimatedMonthlySalesQty: string;
  defaultPaymentMethodId: string;
  effectiveFrom: string;
}

const EMPTY_PARAMS_FORM: ParamsForm = {
  taxPercent: "0",
  defaultLossPercent: "0",
  targetMarginPercent: "0",
  estimatedMonthlySalesQty: "1",
  defaultPaymentMethodId: "",
  effectiveFrom: todayIso(),
};

export function Pricing() {
  const [costs, setCosts] = useState<FixedCost[]>([]);
  const [paymentMethods, setPaymentMethods] = useState<PaymentMethod[]>([]);
  const [params, setParams] = useState<PricingParameters | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);

  const [showCostForm, setShowCostForm] = useState(false);
  const [costForm, setCostForm] = useState<NewCostForm>(EMPTY_COST_FORM);
  const [costFormError, setCostFormError] = useState<string | null>(null);
  const [savingCost, setSavingCost] = useState(false);

  const [paramsForm, setParamsForm] = useState<ParamsForm>(EMPTY_PARAMS_FORM);
  const [paramsError, setParamsError] = useState<string | null>(null);
  const [savingParams, setSavingParams] = useState(false);
  const [paramsSaved, setParamsSaved] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setLoadError(null);
    try {
      const [costsResult, methodsResult, paramsResult] = await Promise.all([
        api.listFixedCosts(),
        api.listPaymentMethods(),
        api.getPricingParameters(),
      ]);
      setCosts(costsResult);
      setPaymentMethods(methodsResult);
      setParams(paramsResult);
      setParamsForm(
        paramsResult
          ? {
              taxPercent: toInputDecimal(paramsResult.taxPercent),
              defaultLossPercent: toInputDecimal(paramsResult.defaultLossPercent),
              targetMarginPercent: toInputDecimal(paramsResult.targetMarginPercent),
              estimatedMonthlySalesQty: toInputDecimal(paramsResult.estimatedMonthlySalesQty),
              defaultPaymentMethodId: paramsResult.defaultPaymentMethodId?.toString() ?? "",
              effectiveFrom: todayIso(),
            }
          : { ...EMPTY_PARAMS_FORM },
      );
    } catch (err) {
      setLoadError(messageFor(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  async function submitCostForm(event: React.FormEvent) {
    event.preventDefault();
    setCostFormError(null);
    setSavingCost(true);
    try {
      await api.createFixedCost({
        name: costForm.name,
        category: costForm.category,
        monthlyAmount: costForm.monthlyAmount,
        effectiveFrom: costForm.effectiveFrom,
      });
      setShowCostForm(false);
      setCostForm({ ...EMPTY_COST_FORM, effectiveFrom: todayIso() });
      await load();
    } catch (err) {
      setCostFormError(messageFor(err));
    } finally {
      setSavingCost(false);
    }
  }

  async function toggleCostActive(cost: FixedCost) {
    try {
      await api.setFixedCostActive(cost.id, !cost.active);
      await load();
    } catch (err) {
      setLoadError(messageFor(err));
    }
  }

  async function submitParamsForm(event: React.FormEvent) {
    event.preventDefault();
    setParamsError(null);
    setParamsSaved(false);
    setSavingParams(true);
    try {
      await api.setPricingParameters({
        taxPercent: paramsForm.taxPercent,
        defaultLossPercent: paramsForm.defaultLossPercent,
        targetMarginPercent: paramsForm.targetMarginPercent,
        estimatedMonthlySalesQty: paramsForm.estimatedMonthlySalesQty,
        defaultPaymentMethodId: paramsForm.defaultPaymentMethodId
          ? Number(paramsForm.defaultPaymentMethodId)
          : null,
        effectiveFrom: paramsForm.effectiveFrom,
      });
      setParamsSaved(true);
      await load();
    } catch (err) {
      setParamsError(messageFor(err));
    } finally {
      setSavingParams(false);
    }
  }

  if (loading) return <p>Carregando...</p>;

  return (
    <div>
      {loadError && <div className="error-message">{loadError}</div>}

      <section className="pricing-section">
        <div className="items-toolbar">
          <h2>Custos fixos mensais</h2>
          <button className="primary" onClick={() => setShowCostForm((v) => !v)}>
            {showCostForm ? "Cancelar" : "Novo custo fixo"}
          </button>
        </div>

        {showCostForm && (
          <form className="item-form" onSubmit={(e) => void submitCostForm(e)}>
            {costFormError && <div className="error-message">{costFormError}</div>}
            <div className="field-row">
              <div className="field">
                <label htmlFor="cost-name">Nome</label>
                <input
                  id="cost-name"
                  value={costForm.name}
                  onChange={(e) => setCostForm({ ...costForm, name: e.target.value })}
                  required
                  autoFocus
                />
              </div>
              <div className="field">
                <label htmlFor="cost-category">Categoria</label>
                <select
                  id="cost-category"
                  value={costForm.category}
                  onChange={(e) =>
                    setCostForm({ ...costForm, category: e.target.value as FixedCostCategory })
                  }
                >
                  {FIXED_COST_CATEGORIES.map((category) => (
                    <option key={category} value={category}>
                      {FIXED_COST_CATEGORY_LABELS[category]}
                    </option>
                  ))}
                </select>
              </div>
            </div>
            <div className="field-row">
              <div className="field">
                <label htmlFor="cost-amount">Valor mensal (R$)</label>
                <input
                  id="cost-amount"
                  value={costForm.monthlyAmount}
                  onChange={(e) => setCostForm({ ...costForm, monthlyAmount: e.target.value })}
                  inputMode="decimal"
                />
              </div>
              <div className="field">
                <label htmlFor="cost-effective-from">Em vigor a partir de</label>
                <input
                  id="cost-effective-from"
                  type="date"
                  value={costForm.effectiveFrom}
                  onChange={(e) => setCostForm({ ...costForm, effectiveFrom: e.target.value })}
                  required
                />
              </div>
            </div>
            <div className="form-actions">
              <button type="submit" className="primary" disabled={savingCost}>
                {savingCost ? "Salvando..." : "Salvar"}
              </button>
            </div>
          </form>
        )}

        <table className="items-table">
          <thead>
            <tr>
              <th>Nome</th>
              <th>Categoria</th>
              <th>Valor mensal</th>
              <th>Status</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {costs.map((cost) => (
              <tr key={cost.id} className={cost.active ? undefined : "inactive-row"}>
                <td>{cost.name}</td>
                <td>{FIXED_COST_CATEGORY_LABELS[cost.category]}</td>
                <td>{formatCurrency(cost.monthlyAmount)}</td>
                <td>{cost.active ? "Ativo" : "Inativo"}</td>
                <td className="row-actions">
                  <button className="link" onClick={() => void toggleCostActive(cost)}>
                    {cost.active ? "Desativar" : "Reativar"}
                  </button>
                </td>
              </tr>
            ))}
            {costs.length === 0 && (
              <tr>
                <td colSpan={5}>Nenhum custo fixo cadastrado.</td>
              </tr>
            )}
          </tbody>
        </table>
      </section>

      <section className="pricing-section">
        <h2>Parâmetros de venda</h2>
        <p className="subtitle">
          Usados pela calculadora de preço recomendado: imposto, perda/quebra padrão, margem
          alvo, volume de vendas estimado e a forma de pagamento usada para estimar a taxa.
        </p>

        <form className="item-form" onSubmit={(e) => void submitParamsForm(e)}>
          {paramsError && <div className="error-message">{paramsError}</div>}
          {paramsSaved && !paramsError && (
            <div className="success-message">Parâmetros salvos.</div>
          )}

          <div className="field-row">
            <div className="field">
              <label htmlFor="params-tax">Imposto sobre a venda (%)</label>
              <input
                id="params-tax"
                value={paramsForm.taxPercent}
                onChange={(e) => setParamsForm({ ...paramsForm, taxPercent: e.target.value })}
                inputMode="decimal"
              />
            </div>
            <div className="field">
              <label htmlFor="params-loss">Perda/quebra padrão (%)</label>
              <input
                id="params-loss"
                value={paramsForm.defaultLossPercent}
                onChange={(e) =>
                  setParamsForm({ ...paramsForm, defaultLossPercent: e.target.value })
                }
                inputMode="decimal"
              />
            </div>
          </div>

          <div className="field-row">
            <div className="field">
              <label htmlFor="params-margin">Margem líquida alvo (%)</label>
              <input
                id="params-margin"
                value={paramsForm.targetMarginPercent}
                onChange={(e) =>
                  setParamsForm({ ...paramsForm, targetMarginPercent: e.target.value })
                }
                inputMode="decimal"
              />
            </div>
            <div className="field">
              <label htmlFor="params-volume">Volume de vendas estimado por mês</label>
              <input
                id="params-volume"
                value={paramsForm.estimatedMonthlySalesQty}
                onChange={(e) =>
                  setParamsForm({ ...paramsForm, estimatedMonthlySalesQty: e.target.value })
                }
                inputMode="decimal"
              />
            </div>
          </div>

          <div className="field-row">
            <div className="field">
              <label htmlFor="params-payment-method">
                Forma de pagamento padrão (para estimar a taxa)
              </label>
              <select
                id="params-payment-method"
                value={paramsForm.defaultPaymentMethodId}
                onChange={(e) =>
                  setParamsForm({ ...paramsForm, defaultPaymentMethodId: e.target.value })
                }
              >
                <option value="">Nenhuma (sem taxa)</option>
                {paymentMethods.map((method) => (
                  <option key={method.id} value={method.id}>
                    {method.name} ({formatQuantity(method.feePercent)}%)
                  </option>
                ))}
              </select>
            </div>
            <div className="field">
              <label htmlFor="params-effective-from">Em vigor a partir de</label>
              <input
                id="params-effective-from"
                type="date"
                value={paramsForm.effectiveFrom}
                onChange={(e) => setParamsForm({ ...paramsForm, effectiveFrom: e.target.value })}
                required
              />
            </div>
          </div>

          <div className="form-actions">
            <button type="submit" className="primary" disabled={savingParams}>
              {savingParams ? "Salvando..." : "Salvar parâmetros"}
            </button>
          </div>
        </form>

        {!params && (
          <p className="subtitle">
            Nenhum parâmetro configurado ainda — a calculadora de preço não funciona até isso ser
            salvo pela primeira vez.
          </p>
        )}
      </section>
    </div>
  );
}
