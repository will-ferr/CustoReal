import { useState } from "react";

import { api, CommandError } from "../lib/api";
import { errorMessage, type User } from "../types";

interface BootstrapProps {
  onBootstrapped: (user: User) => void;
}

/** Shown only on the very first run, when the `users` table is still
 * empty — creates the owner account everything else is authorized
 * through. `api.bootstrapOwner` fails on every call after the first, so
 * there is no risk of this screen being reachable again later. */
export function Bootstrap({ onBootstrapped }: BootstrapProps) {
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  async function handleSubmit(event: React.FormEvent) {
    event.preventDefault();
    setError(null);

    if (password !== confirmPassword) {
      setError("As senhas não coincidem.");
      return;
    }

    setSubmitting(true);
    try {
      const user = await api.bootstrapOwner(username, password);
      onBootstrapped(user);
    } catch (err) {
      setError(err instanceof CommandError ? errorMessage(err.appError) : "Erro inesperado.");
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <div className="centered-screen">
      <form className="card" onSubmit={handleSubmit}>
        <h1>Bem-vindo ao CustoReal</h1>
        <p className="subtitle">Crie a conta do dono para começar a usar o sistema.</p>

        {error && <div className="error-message">{error}</div>}

        <div className="field">
          <label htmlFor="bootstrap-username">Usuário</label>
          <input
            id="bootstrap-username"
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            autoFocus
            required
          />
        </div>

        <div className="field">
          <label htmlFor="bootstrap-password">Senha</label>
          <input
            id="bootstrap-password"
            type="password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            minLength={8}
            required
          />
        </div>

        <div className="field">
          <label htmlFor="bootstrap-confirm">Confirmar senha</label>
          <input
            id="bootstrap-confirm"
            type="password"
            value={confirmPassword}
            onChange={(e) => setConfirmPassword(e.target.value)}
            minLength={8}
            required
          />
        </div>

        <button type="submit" className="primary" disabled={submitting}>
          {submitting ? "Criando conta..." : "Criar conta do dono"}
        </button>
      </form>
    </div>
  );
}
