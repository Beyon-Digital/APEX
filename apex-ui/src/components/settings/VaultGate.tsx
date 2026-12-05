import React, { useCallback, useEffect, useState } from 'react';
import { vaultInit, vaultStatus, vaultUnlock } from '../../lib/tauri';
import { useVaultStore } from '../../stores/vaultStore';
import { Modal } from '../app/Modal';
import { Button } from '../ui/button';
import { Input } from '../ui/input';

const MIN_PASSPHRASE = 8;

/**
 * Asked when the credential vault is uninitialized or locked. Paper trading and free market data work
 * without it, so it can be dismissed: with its button or with Escape, never by a stray click.
 */
export const VaultGate: React.FC = () => {
  const status = useVaultStore((s) => s.status);
  const dismissed = useVaultStore((s) => s.dismissed);
  const setStatus = useVaultStore((s) => s.setStatus);
  const dismiss = useVaultStore((s) => s.dismiss);
  const [passphrase, setPassphrase] = useState('');
  const [confirm, setConfirm] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    vaultStatus()
      .then((result) => setStatus(result.status))
      .catch(() => setStatus('unlocked')); // no vault backend (web preview)
  }, [setStatus]);

  const creating = status === 'uninitialized';
  const mismatch = creating && confirm.length > 0 && confirm !== passphrase;
  const canSubmit = passphrase.length >= (creating ? MIN_PASSPHRASE : 1) && (!creating || confirm === passphrase) && !busy;

  const close = () => {
    setPassphrase('');
    setConfirm('');
    setError(null);
    dismiss();
  };

  const submit = useCallback(async (event: React.FormEvent) => {
    event.preventDefault();
    if (!canSubmit) return;
    setBusy(true);
    setError(null);
    try {
      const result = creating ? await vaultInit(passphrase) : await vaultUnlock(passphrase);
      setStatus(result.status);
      setPassphrase('');
      setConfirm('');
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }, [canSubmit, creating, passphrase, setStatus]);

  if (status === null || status === 'unlocked' || dismissed) return null;

  return (
    <Modal
      title={creating ? 'Create credential vault' : 'Unlock credential vault'}
      onClose={close}
      closeLabel="Continue without the vault"
      keepOnOutsideClick
      testId="vault-gate"
    >
      <form onSubmit={submit} className="flex flex-col gap-3">
        <p className="text-sm text-text-2">
          {creating
            ? 'Broker and API keys you enter in the app are encrypted with this passphrase. It is never stored, so it cannot be recovered if lost.'
            : 'Enter your passphrase to bring your saved broker and API-key adapters online.'}
        </p>
        <label className="flex flex-col gap-1 text-sm font-medium">
          Passphrase
          <Input
            type="password"
            data-autofocus
            value={passphrase}
            onChange={(e) => setPassphrase(e.target.value)}
            autoComplete={creating ? 'new-password' : 'current-password'}
            data-testid="vault-passphrase-input"
          />
        </label>
        {creating && (
          <div className="flex flex-col gap-1">
            <label className="flex flex-col gap-1 text-sm font-medium">
              Confirm passphrase
              <Input
                type="password"
                value={confirm}
                onChange={(e) => setConfirm(e.target.value)}
                autoComplete="new-password"
                aria-invalid={mismatch || undefined}
                data-testid="vault-confirm-input"
              />
            </label>
            <p className={mismatch ? 'text-sm text-danger' : 'text-xs text-text-3'}>
              {mismatch ? 'Passphrases do not match.' : `At least ${MIN_PASSPHRASE} characters.`}
            </p>
          </div>
        )}
        {error && <p role="alert" className="break-words text-sm text-danger" data-testid="vault-error">{error}</p>}
        <div className="mt-2 flex flex-wrap items-center justify-between gap-2">
          <Button variant="ghost" onClick={close} data-testid="vault-skip">Continue with paper trading only</Button>
          <Button type="submit" variant="primary" disabled={!canSubmit} data-testid="vault-submit">
            {busy ? 'Working…' : creating ? 'Create vault' : 'Unlock'}
          </Button>
        </div>
      </form>
    </Modal>
  );
};
