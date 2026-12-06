import React, { useEffect, useState } from 'react';
import { clearPluginCredential, setPluginCredential } from '../../lib/tauri';
import type { PluginViewDto } from '../../lib/types';
import { StatusLabel, type Tone } from '../app/StatusLabel';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { openVault } from './openVault';

type Credential = PluginViewDto['credentials'][number];

const STORED: Record<Credential['stored'], { tone: Tone; label: string }> = {
  none: { tone: 'off', label: 'Not stored' },
  set: { tone: 'ok', label: 'Stored in the vault' },
  needs_reentry: { tone: 'attention', label: 'Enter it again' },
};

interface Props {
  plugin: PluginViewDto;
  credential: Credential;
  unlocked: boolean;
  initialized: boolean;
  onChanged: () => Promise<void>;
}

/** The values of one credential. They go to the vault and are never shown again. */
export const CredentialForm: React.FC<Props> = ({ plugin, credential, unlocked, initialized, onChanged }) => {
  const [values, setValues] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);

  // What was typed does not outlive the vault being locked.
  useEffect(() => { if (!unlocked) setValues({}); }, [unlocked]);

  const act = async (action: () => Promise<void>, done: string) => {
    setBusy(true);
    setNotice(null);
    try {
      await action();
      setValues({});
      setNotice({ ok: true, text: done });
      await onChanged();
    } catch (err) {
      setNotice({ ok: false, text: err instanceof Error ? err.message : String(err) });
    } finally {
      setBusy(false);
    }
  };

  const complete = credential.fields.every((field) => (values[field] ?? '').trim().length > 0);
  const stored = STORED[credential.stored];
  const id = `plugin-credential-${plugin.id}-${credential.name}`;

  return (
    <form
      className="flex flex-col gap-2"
      aria-labelledby={`${id}-name`}
      data-testid={`plugin-credential-${credential.name}`}
      onSubmit={(event) => {
        event.preventDefault();
        if (complete && unlocked && !busy) void act(() => setPluginCredential(plugin.id, credential.name, values), 'Stored.');
      }}
    >
      <div className="flex flex-wrap items-center justify-between gap-x-3 text-sm">
        <p id={`${id}-name`} className="font-medium text-text">{credential.name}</p>
        {credential.granted && <StatusLabel tone={stored.tone} code={credential.stored} testId={`plugin-credential-state-${credential.name}`}>{stored.label}</StatusLabel>}
      </div>
      <p className="break-words text-xs text-text-3">Sent only to {credential.hosts.join(', ')}.</p>
      {!credential.granted ? (
        <p className="text-sm text-text-2">Not granted. Install the package again to grant it.</p>
      ) : (
        <>
          {credential.stored === 'needs_reentry' && <p className="text-sm text-text-2">It may now be sent to more places than when you typed it, so it is not used until typed again.</p>}
          <div className="grid gap-2 sm:grid-cols-2">
            {credential.fields.map((field) => (
              <label key={field} className="flex flex-col gap-1 text-sm font-medium text-text">
                {field}
                {/* Read-only rather than disabled while locked, so that it can still be reached and read about. */}
                <Input
                  size="compact"
                  type="password"
                  autoComplete="off"
                  value={values[field] ?? ''}
                  readOnly={!unlocked}
                  onChange={(e) => setValues({ ...values, [field]: e.target.value })}
                  data-testid={`plugin-field-${credential.name}-${field}`}
                />
              </label>
            ))}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {unlocked ? (
              <>
                <Button type="submit" size="compact" disabled={!complete || busy} data-testid={`plugin-credential-save-${credential.name}`}>Save credential</Button>
                {credential.stored !== 'none' && (
                  <Button size="compact" variant="ghost" disabled={busy} onClick={() => void act(() => clearPluginCredential(plugin.id, credential.name), 'Removed.')} data-testid={`plugin-credential-clear-${credential.name}`}>
                    Remove stored values
                  </Button>
                )}
              </>
            ) : (
              <>
                <p className="min-w-0 flex-1 basis-48 text-sm text-text-2" data-testid={`plugin-credential-locked-${credential.name}`}>
                  {initialized ? 'The vault is locked, so credentials cannot be stored or used.' : 'There is no credential vault yet.'}
                </p>
                <Button size="compact" onClick={() => void openVault()}>{initialized ? 'Unlock vault' : 'Create vault'}</Button>
              </>
            )}
          </div>
        </>
      )}
      {notice && <p role={notice.ok ? 'status' : 'alert'} className={notice.ok ? 'text-sm text-text-2' : 'break-words text-sm text-danger'}>{notice.text}</p>}
    </form>
  );
};
