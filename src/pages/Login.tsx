import { useState } from "react";

import { api, CommandError } from "../lib/api";
import { errorMessage, type User } from "../types";

interface LoginProps {
  onLoggedIn: (user: User) => void;
}

export function Login({ onLoggedIn }: LoginProps) {
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  async function handleSubmit(event: React.FormEvent) {
    event.preventDefault();
    setError(null);
    setSubmitting(true);
    try {
      const user = await api.login(username, password);
      onLoggedIn(user);
    } catch (err) {
      // login's only failure mode is InvalidCredentials — the backend
      // deliberately never distinguishes "wrong password" from "unknown
      // username", and neither does this screen.
      setError(err instanceof CommandError ? errorMessage(err.appError) : "Erro inesperado.");
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <div className="centered-screen">
      <form className="card" onSubmit={handleSubmit}>
        <h1>CustoReal</h1>
        <p className="subtitle">Entre com seu usuário e senha.</p>

        {error && <div className="error-message">{error}</div>}

        <div className="field">
          <label htmlFor="login-username">Usuário</label>
          <input
            id="login-username"
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            autoFocus
            required
          />
        </div>

        <div className="field">
          <label htmlFor="login-password">Senha</label>
          <input
            id="login-password"
            type="password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            required
          />
        </div>

        <button type="submit" className="primary" disabled={submitting}>
          {submitting ? "Entrando..." : "Entrar"}
        </button>
      </form>
    </div>
  );
}
