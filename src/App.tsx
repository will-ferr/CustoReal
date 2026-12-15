import { useCallback, useEffect, useState } from "react";

import { api, CommandError } from "./lib/api";
import { Bootstrap } from "./pages/Bootstrap";
import { Login } from "./pages/Login";
import { errorMessage, type User } from "./types";

type Screen =
  | { kind: "loading" }
  | { kind: "error"; message: string }
  | { kind: "bootstrap" }
  | { kind: "login" }
  | { kind: "authenticated"; user: User };

export function App() {
  const [screen, setScreen] = useState<Screen>({ kind: "loading" });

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
