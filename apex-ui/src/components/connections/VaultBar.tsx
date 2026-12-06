import React, { useState } from 'react';
import { importEnvCredentials, vaultLock } from '../../lib/tauri';
import { useVaultStore } from '../../stores/vaultStore';
import { StatusLabel } from '../app/StatusLabel';
import { Button } from '../ui/button';

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

/**
 * The credential vault, said once above whatever needs it: its state and the one action that
 * changes it. The caller reads the vault; `onChanged` asks it to read again.
 */
export const VaultBar: React.FC<{ onChanged: () => void | Promise<void>; secondary?: boolean }> = ({ onChanged, secondary }) => {
  const vault = useVaultStore((s) => s.status);
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);

  const act = async (action: () => Promise<string | null>) => {
    setNotice(null);
    try {
      const text = await action();
      if (text) setNotice({ ok: true, text });
      await onChanged();
    } catch (err) {
      setNotice({ ok: false, text: errorText(err) });
    }
  };
  const lock = () => act(async () => {
    useVaultStore.getState().setStatus((await vaultLock()).status);
    return null;
  });
  const importEnv = () => act(async () => {
    const result = await importEnvCredentials();
    return result.imported.length > 0 ? `Imported ${result.imported.length} value(s) from ${result.source}.` : 'Nothing to import.';
  });

  const open = () => useVaultStore.setState({ dismissed: false });
  const missing = vault === 'uninitialized';

  return (
    <div className="flex flex-col gap-2" data-testid="vault-bar">
      {vault === 'unlocked' || vault === null ? (
        <div className="flex flex-wrap items-center gap-2 text-sm">
          <span className="mr-auto" data-testid="vault-state">
            {vault === null ? <span className="text-text-3">Reading the vault…</span> : <StatusLabel tone="ok">Vault unlocked</StatusLabel>}
          </span>
          {vault === 'unlocked' && (
            <>
              <Button size="compact" variant="ghost" onClick={() => void importEnv()} data-testid="vault-import-env">Import .env</Button>
              <Button size="compact" onClick={() => void lock()} data-testid="vault-lock">Lock vault</Button>
            </>
          )}
        </div>
      ) : (
        <div className="flex flex-wrap items-center gap-3 rounded border border-border-strong bg-surface p-3 text-sm">
          <div className="min-w-0 flex-1 basis-64">
            <p className="font-medium" data-testid="vault-state"><StatusLabel tone="attention">{missing ? 'No vault yet' : 'Vault locked'}</StatusLabel></p>
            <p className="text-text-2">
              {missing ? 'Broker and API keys are saved in it. Paper trading and Yahoo Finance work without one.'
                : 'Saved keys are not in use, and credentials are read-only.'}
            </p>
          </div>
          <Button variant={secondary ? 'secondary' : 'primary'} size="compact" onClick={open} data-testid="vault-open-gate">{missing ? 'Create vault' : 'Unlock vault'}</Button>
        </div>
      )}
      {notice && <p role={notice.ok ? 'status' : 'alert'} className={notice.ok ? 'text-sm text-text-2' : 'text-sm text-danger'} data-testid="vault-notice">{notice.text}</p>}
    </div>
  );
};
