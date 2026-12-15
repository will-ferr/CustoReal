import { useEffect, useState } from "react";

import { api } from "./lib/api";
import { Bootstrap } from "./pages/Bootstrap";
import { Login } from "./pages/Login";
import type { User } from "./types";

type Screen =
  | { kind: "loading" }
  | { kind: "bootstrap" }
  | { kind: "login" }
  | { kind: "authenticated"; user: User };

export function App() {
  const [screen, setScreen] = useState<Screen>({ kind: "loading" });

  useEffect(() => {
    let cancelled = false;

    async function resolveInitialScreen() {
      const needsBootstrap = await api.needsBootstrap();
      if (cancelled) return;
      if (needsBootstrap) {
        setScreen({ kind: "bootstrap" });
        return;
      }

      const user = await api.currentUser();
      if (cancelled) return;
      setScreen(user ? { kind: "authenticated", user } : { kind: "login" });
    }

    void resolveInitialScreen();
    return () => {
      cancelled = true;
    };
  }, []);

  async function handleLogout() {
    await api.logout();
    setScreen({ kind: "login" });
  }

  switch (screen.kind) {
    case "loading":
      return null;

    case "bootstrap":
      return <Bootstrap onBootstrapped={(user) => setScreen({ kind: "authenticated", user })} />;

    case "login":
      return <Login onLoggedIn={(user) => setScreen({ kind: "authenticated", user })} />;

    case "authenticated":
      return (
        <div className="app-shell">
          <header className="app-header">
            <strong>CustoReal</strong>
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
            <p>
              Próximas telas: cadastros, calculadora de preço recomendado, movimentação de
              estoque e frente de venda.
            </p>
          </main>
        </div>
      );
  }
}
