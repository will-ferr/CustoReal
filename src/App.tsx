import { useCallback, useEffect, useState } from "react";

import { api, CommandError } from "./lib/api";
import { Bootstrap } from "./pages/Bootstrap";
import { Estoque } from "./pages/Estoque";
import { Items } from "./pages/Items";
import { Login } from "./pages/Login";
import { Pricing } from "./pages/Pricing";
import { Venda, type CartLine } from "./pages/Venda";
import {
  canAdjustStockManually,
  canCancelSale,
  canViewFinancials,
  errorMessage,
  type User,
} from "./types";

type Tab = "venda" | "items" | "estoque" | "pricing";

type Screen =
  | { kind: "loading" }
  | { kind: "error"; message: string }
  | { kind: "bootstrap" }
  | { kind: "login" }
  | { kind: "authenticated"; user: User };

export function App() {
  const [screen, setScreen] = useState<Screen>({ kind: "loading" });
  const [tab, setTab] = useState<Tab>("venda");

  // Lifted out of <Venda> itself: a forced re-login (15-minute idle
  // session timeout) swaps this whole switch to the "login" case, which
  // unmounts <Venda> and would otherwise discard a cart mid-sale. Living
  // here, in a component that is never itself unmounted by a screen
  // change, lets the cashier log back in and find the same cart —
  // possibly under a different login, which is fine: whoever finalizes a
  // sale is who it's recorded against, and nothing in a cart (item names,
  // quantities, the item's already-public sale price) is cost/margin data
  // that a different role shouldn't see.
  const [vendaCart, setVendaCart] = useState<CartLine[]>([]);
  const [vendaPaymentMethodId, setVendaPaymentMethodId] = useState("");

  const resolveInitialScreen = useCallback(async () => {
    setScreen({ kind: "loading" });
    try {
      const needsBootstrap = await api.needsBootstrap();
      if (needsBootstrap) {
        setScreen({ kind: "bootstrap" });
        return;
      }

      const user = await api.currentUser();
      setScreen(user ? { kind: "authenticated", user } : { kind: "login" });
    } catch (err) {
      // A rejection here (e.g. the backend's Internal error) must not
      // leave the app stuck on a blank "loading" screen forever — there
      // is no later retry trigger once the initial effect has already run.
      setScreen({
        kind: "error",
        message: err instanceof CommandError ? errorMessage(err.appError) : "Erro inesperado.",
      });
    }
  }, []);

  useEffect(() => {
    void resolveInitialScreen();
  }, [resolveInitialScreen]);

  // The backend expires an idle session on its own (see
  // src-tauri/src/error.rs::touch_session), but nothing pushes that change
  // to an already-open window — without this poll, a session that expired
  // ten minutes ago would still look "logged in" here until the user
  // happened to click something. current_user deliberately checks without
  // refreshing the session's own activity timestamp (see peek_session), so
  // this poll cannot itself be the "activity" that keeps the session alive.
  useEffect(() => {
    if (screen.kind !== "authenticated") return;

    const intervalId = window.setInterval(() => {
      void api
        .currentUser()
        .then((user) => {
          if (!user) {
            setScreen({ kind: "login" });
          }
        })
        .catch(() => {
          // A transient failure here (e.g. the backend's Internal error)
          // should not kick an otherwise-valid session back to the login
          // screen — just skip this tick and let the next poll retry.
        });
    }, 60_000);

    return () => window.clearInterval(intervalId);
  }, [screen.kind]);

  async function handleLogout() {
    await api.logout();
    setScreen({ kind: "login" });
  }

  switch (screen.kind) {
    case "loading":
      return null;

    case "error":
      return (
        <div className="centered-screen">
          <div className="card">
            <h1>Não foi possível carregar</h1>
            <p className="subtitle">{screen.message}</p>
            <button className="primary" onClick={() => void resolveInitialScreen()}>
              Tentar novamente
            </button>
          </div>
        </div>
      );

    case "bootstrap":
      return <Bootstrap onBootstrapped={(user) => setScreen({ kind: "authenticated", user })} />;

    case "login":
      return <Login onLoggedIn={(user) => setScreen({ kind: "authenticated", user })} />;

    case "authenticated": {
      const canSeeFinancials = canViewFinancials(screen.user.role);
      const canAdjustStock = canAdjustStockManually(screen.user.role);
      const canCancel = canCancelSale(screen.user.role);
      const activeTab = tab === "pricing" && !canSeeFinancials ? "venda" : tab;

      return (
        <div className="app-shell">
          <header className="app-header">
            <div className="app-header-left">
              <strong>CustoReal</strong>
              <nav className="app-nav">
                <button
                  className={activeTab === "venda" ? "nav-tab active" : "nav-tab"}
                  onClick={() => setTab("venda")}
                >
                  Venda
                </button>
                <button
                  className={activeTab === "items" ? "nav-tab active" : "nav-tab"}
                  onClick={() => setTab("items")}
                >
                  Cadastros
                </button>
                <button
                  className={activeTab === "estoque" ? "nav-tab active" : "nav-tab"}
                  onClick={() => setTab("estoque")}
                >
                  Estoque
                </button>
                {canSeeFinancials && (
                  <button
                    className={activeTab === "pricing" ? "nav-tab active" : "nav-tab"}
                    onClick={() => setTab("pricing")}
                  >
                    Custos e precificação
                  </button>
                )}
              </nav>
            </div>
            <div className="who">
              <span>
                {screen.user.username} · {screen.user.role}
              </span>{" "}
              <button className="link" onClick={() => void handleLogout()}>
                Sair
              </button>
            </div>
          </header>
          <main className="app-body">
            {activeTab === "venda" && (
              <Venda
                canCancelSale={canCancel}
                cart={vendaCart}
                onCartChange={setVendaCart}
                paymentMethodId={vendaPaymentMethodId}
                onPaymentMethodIdChange={setVendaPaymentMethodId}
              />
            )}
            {activeTab === "items" && <Items canViewFinancials={canSeeFinancials} />}
            {activeTab === "estoque" && (
              <Estoque canAdjustStockManually={canAdjustStock} canViewFinancials={canSeeFinancials} />
            )}
            {activeTab === "pricing" && <Pricing />}
          </main>
        </div>
      );
    }
  }
}
