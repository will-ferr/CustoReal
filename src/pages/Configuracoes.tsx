import { useCallback, useEffect, useState } from "react";

import { api, CommandError } from "../lib/api";
import { formatDateTime, formatFileSize } from "../lib/format";
import { errorMessage, type BackupInfo } from "../types";

function messageFor(err: unknown): string {
  return err instanceof CommandError ? errorMessage(err.appError) : "Erro inesperado.";
}

interface RestoreTarget {
  fileName: string;
  createdAt: string;
  fromSafetyCopy: boolean;
}

interface ConfiguracoesProps {
  canManageBackups: boolean;
  canRestoreBackup: boolean;
}

function BackupTable({
  backups,
  canRestoreBackup,
  fromSafetyCopy,
  onPickRestore,
}: {
  backups: BackupInfo[];
  canRestoreBackup: boolean;
  fromSafetyCopy: boolean;
  onPickRestore: (target: RestoreTarget) => void;
}) {
  return (
    <table className="items-table">
      <thead>
        <tr>
          <th>Arquivo</th>
          <th>Criado em</th>
          <th>Tamanho</th>
          <th />
        </tr>
      </thead>
      <tbody>
        {backups.map((b) => (
          <tr key={b.fileName}>
            <td>{b.fileName}</td>
            <td>{formatDateTime(b.createdAt)}</td>
            <td>{formatFileSize(b.sizeBytes)}</td>
            <td className="row-actions">
              {canRestoreBackup && (
                <button
                  className="link"
                  onClick={() =>
                    onPickRestore({ fileName: b.fileName, createdAt: b.createdAt, fromSafetyCopy })
                  }
                >
                  Restaurar
                </button>
              )}
            </td>
          </tr>
        ))}
        {backups.length === 0 && (
          <tr>
            <td colSpan={4}>Nenhum backup ainda.</td>
          </tr>
        )}
      </tbody>
    </table>
  );
}

export function Configuracoes({ canManageBackups, canRestoreBackup }: ConfiguracoesProps) {
  const [backups, setBackups] = useState<BackupInfo[]>([]);
  const [safetyCopies, setSafetyCopies] = useState<BackupInfo[]>([]);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);

  const [creating, setCreating] = useState(false);
  const [createdMessage, setCreatedMessage] = useState<string | null>(null);

  const [restoreTarget, setRestoreTarget] = useState<RestoreTarget | null>(null);
  const [restoring, setRestoring] = useState(false);
  const [restoreError, setRestoreError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setLoadError(null);
    try {
      const [backupsResult, safetyResult] = await Promise.all([
        api.listBackups(),
        api.listRestoreSafetyCopies(),
      ]);
      setBackups(backupsResult);
      setSafetyCopies(safetyResult);
    } catch (err) {
      setLoadError(messageFor(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  async function handleCreateBackup() {
    setCreating(true);
    setCreatedMessage(null);
    setLoadError(null);
    try {
      const info = await api.createBackup();
      setCreatedMessage(`Backup criado: ${info.fileName}`);
      await load();
    } catch (err) {
      setLoadError(messageFor(err));
    } finally {
      setCreating(false);
    }
  }

  async function confirmRestore() {
    if (!restoreTarget) return;
    setRestoring(true);
    setRestoreError(null);
    try {
      await api.restoreBackup(restoreTarget.fileName, restoreTarget.fromSafetyCopy);
      // A successful call restarts the whole app process on the backend
      // side, so the IPC channel dies along with it — this promise may
      // reject or simply never settle. Either way there is no further
      // frontend state worth updating: the window is about to reload.
    } catch (err) {
      // `restore_backup` can still reject with an ordinary, pool-still-open
      // error — permission denied, a bad file name, or `validate_backup`
      // rejecting a corrupt/incompatible backup — none of which restart the
      // app. Only a code of "Internal" here actually means the restart cut
      // the IPC channel out from under this call; anything else is a real
      // answer the user needs to see, with the dialog left open to retry.
      if (err instanceof CommandError && err.appError.code !== "Internal") {
        setRestoreError(messageFor(err));
      } else {
        setRestoreError(
          "O aplicativo deveria reiniciar agora. Se esta tela continuar aberta depois de alguns " +
            "segundos, feche e abra o CustoReal manualmente.",
        );
      }
    } finally {
      setRestoring(false);
    }
  }

  if (loading) return <p>Carregando...</p>;

  return (
    <div>
      {loadError && <div className="error-message">{loadError}</div>}
      {createdMessage && !loadError && <div className="success-message">{createdMessage}</div>}

      <section className="pricing-section">
        <div className="items-toolbar">
          <h2>Backups</h2>
          {canManageBackups && (
            <button className="primary" onClick={() => void handleCreateBackup()} disabled={creating}>
              {creating ? "Criando..." : "Fazer backup agora"}
            </button>
          )}
        </div>

        <BackupTable
          backups={backups}
          canRestoreBackup={canRestoreBackup}
          fromSafetyCopy={false}
          onPickRestore={setRestoreTarget}
        />
      </section>

      {safetyCopies.length > 0 && (
        <section className="pricing-section">
          <h2>Cópias antes de restaurar</h2>
          <p className="subtitle">
            Criadas automaticamente sempre que um backup é restaurado — guardam o que estava no
            lugar antes da troca, para desfazer uma restauração feita por engano.
          </p>
          <BackupTable
            backups={safetyCopies}
            canRestoreBackup={canRestoreBackup}
            fromSafetyCopy={true}
            onPickRestore={setRestoreTarget}
          />
        </section>
      )}

      {restoreTarget && (
        <div className="item-form">
          <h3>Confirmar restauração</h3>
          {restoreError && <div className="error-message">{restoreError}</div>}
          <p>
            Isso vai substituir <strong>todos os dados atuais</strong> pelo backup de{" "}
            <strong>{formatDateTime(restoreTarget.createdAt)}</strong> ({restoreTarget.fileName}).
            Uma cópia de segurança do que está agora é feita automaticamente antes da troca, mas
            qualquer coisa registrada depois desse backup será perdida. O aplicativo vai reiniciar
            em seguida.
          </p>
          <div className="form-actions">
            <button
              type="button"
              className="link"
              onClick={() => setRestoreTarget(null)}
              disabled={restoring}
            >
              Cancelar
            </button>
            <button className="danger" onClick={() => void confirmRestore()} disabled={restoring}>
              {restoring ? "Restaurando..." : "Confirmar restauração"}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
