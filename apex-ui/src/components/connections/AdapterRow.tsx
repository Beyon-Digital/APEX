import React, { useEffect, useState } from 'react';
import { ChevronDown, ChevronUp } from 'lucide-react';
import { deleteAdapterConfig, saveAdapterConfig, setAdapterEnabled, testAdapterConnection } from '../../lib/tauri';
import type { AdapterConfigDto, AdapterSchemaDto, AdapterTestResultDto, VaultStatus } from '../../lib/types';
import { useVaultStore } from '../../stores/vaultStore';
import { ConfirmDialog } from '../app/ConfirmDialog';
import { StatusLabel } from '../app/StatusLabel';
import { Button } from '../ui/button';
import { Checkbox } from '../ui/checkbox';
import { Input } from '../ui/input';
import { hasSaved } from './status';

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

/** Settings compared by what they hold: the app sends them in no fixed order. */
const fingerprint = (settings: Record<string, string>) => JSON.stringify(Object.entries(settings).sort(([a], [b]) => a.localeCompare(b)));

interface Props {
  schema: AdapterSchemaDto;
  config: AdapterConfigDto;
  vault: VaultStatus | null;
  onChanged: () => void | Promise<void>;
  /** What the row says before it is opened. */
  summary: React.ReactNode;
  /** More under the fields, for what the form does not cover. */
  children?: React.ReactNode;
}

/**
 * One adapter: what it is, whether it is on, and when opened its credentials, with save, test and
 * remove. Secrets are written and never read back.
 */
export const AdapterRow: React.FC<Props> = ({ schema, config, vault, onChanged, summary, children }) => {
  const id = schema.adapter_id;
  const name = schema.display_name;
  const unlocked = vault === 'unlocked';
  const missing = vault === 'uninitialized';
  const [open, setOpen] = useState(false);
  const [settings, setSettings] = useState<Record<string, string>>(config.settings);
  const [secrets, setSecrets] = useState<Record<string, string>>({});
  const [cleared, setCleared] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);
  const [tested, setTested] = useState<AdapterTestResultDto | null>(null);
  const [removing, setRemoving] = useState(false);

  // Reset only when the saved values really change, not whenever they are read again.
  const savedKey = fingerprint(config.settings);
  useEffect(() => setSettings(config.settings), [savedKey]); // eslint-disable-line react-hooks/exhaustive-deps
  // Typed but unsaved secrets must not outlive the vault being locked.
  useEffect(() => {
    if (unlocked) return;
    setSecrets({});
    setCleared([]);
  }, [unlocked]);

  const dirty = Object.values(secrets).some((v) => v.trim() !== '') || cleared.length > 0 || fingerprint(settings) !== savedKey;

  const run = async (action: () => Promise<void>, done?: string) => {
    setBusy(true);
    setNotice(null);
    setTested(null);
    try {
      await action();
      if (done) setNotice({ ok: true, text: done });
    } catch (err) {
      setNotice({ ok: false, text: errorText(err) });
    } finally {
      setBusy(false);
    }
  };
  const forget = () => {
    setSecrets({});
    setCleared([]);
  };
  const save = () => run(async () => {
    await saveAdapterConfig({ adapter_id: id, enabled: config.enabled, settings, secrets, clear_secrets: cleared });
    forget();
    await onChanged();
  }, 'Saved and applied.');
  const test = () => run(async () => setTested(await testAdapterConnection(id)));
  const remove = () => {
    setRemoving(false);
    void run(async () => {
      await deleteAdapterConfig(id);
      forget();
      await onChanged();
    }, 'Credentials removed.');
  };
  const enable = () => run(async () => {
    await setAdapterEnabled(id, !config.enabled);
    await onChanged();
  });

  const why = `adapter-why-${id}`;
  const locked = unlocked ? undefined : why;
  const toggleLabel = open ? 'Close' : hasSaved(config) ? 'Edit' : 'Set up';
  const Chevron = open ? ChevronUp : ChevronDown;

  return (
    <div className="border-b border-border py-3" data-testid={`adapter-card-${id}`}>
      <div className="flex flex-wrap items-start gap-x-4 gap-y-2">
        <div className="min-w-0 flex-1 basis-64">{summary}</div>
        <div className="flex shrink-0 items-center gap-4">
          <label className="flex items-center gap-2 text-sm text-text-2" title={unlocked ? undefined : 'Needs an unlocked vault'}>
            <Checkbox checked={config.enabled} disabled={busy} aria-disabled={!unlocked || undefined} aria-label={`${name} enabled`}
              onChange={() => { if (unlocked) void enable(); }} data-testid={`adapter-enabled-${id}`} />
            Enabled
          </label>
          <Button size="compact" className="w-24" onClick={() => setOpen((v) => !v)} aria-expanded={open} aria-controls={`adapter-body-${id}`}
            aria-label={`${toggleLabel} ${name}`} data-testid={`adapter-expand-${id}`}>
            {toggleLabel}
            <Chevron size={16} strokeWidth={1.5} aria-hidden="true" />
          </Button>
        </div>
      </div>

      {open && (
        <div id={`adapter-body-${id}`} className="mt-3 flex max-w-reading flex-col gap-3">
          <p className="text-sm text-text-2">{schema.description}</p>
          {!unlocked && (
            <p className="flex flex-wrap items-center gap-2 text-sm" data-testid={`adapter-locked-${id}`}>
              <span id={why}>{missing ? 'Read-only until you create a vault.' : 'Read-only until the vault is unlocked.'}</span>
              <Button size="compact" variant="ghost" onClick={() => useVaultStore.setState({ dismissed: false })} data-testid={`adapter-unlock-${id}`}>
                {missing ? 'Create vault' : 'Unlock'}
              </Button>
            </p>
          )}
          <div className="grid gap-3 sm:grid-cols-2">
            {schema.fields.map((field) => {
              const testId = `adapter-field-${id}-${field.key}`;
              if (field.kind === 'toggle') {
                return (
                  <label key={field.key} className="flex items-start gap-2 text-sm sm:col-span-2">
                    <Checkbox className="mt-0.5" checked={settings[field.key] === 'true'} data-testid={testId}
                      aria-disabled={!unlocked || undefined} aria-describedby={locked}
                      onChange={(e) => { if (unlocked) setSettings({ ...settings, [field.key]: e.target.checked ? 'true' : 'false' }); }} />
                    <span>{field.label}{field.help && <span className="block text-xs text-text-3">{field.help}</span>}</span>
                  </label>
                );
              }
              const secret = field.kind === 'secret';
              const stored = secret && config.secrets_configured.includes(field.key) && !cleared.includes(field.key);
              return (
                <div key={field.key} className="flex min-w-0 flex-col items-start gap-1">
                  <label className="flex w-full min-w-0 flex-col gap-1 text-sm font-medium">
                    {field.required ? `${field.label} (required)` : field.label}
                    <Input
                      type={secret ? 'password' : 'text'}
                      autoComplete="off"
                      spellCheck={false}
                      className="font-normal read-only:bg-surface-2"
                      value={secret ? secrets[field.key] ?? '' : settings[field.key] ?? ''}
                      placeholder={stored ? '•••••••• saved' : field.help}
                      title={field.help || undefined}
                      // Read-only, not disabled: the field still takes focus and says why.
                      readOnly={!unlocked}
                      aria-readonly={!unlocked}
                      aria-describedby={locked}
                      data-testid={testId}
                      onChange={(e) => {
                        if (!unlocked) return;
                        if (secret) setSecrets({ ...secrets, [field.key]: e.target.value });
                        else setSettings({ ...settings, [field.key]: e.target.value });
                      }}
                    />
                  </label>
                  {stored && unlocked && (
                    <Button size="compact" variant="ghost" onClick={() => setCleared([...cleared, field.key])} data-testid={`adapter-clear-${id}-${field.key}`}>
                      Remove saved value
                    </Button>
                  )}
                </div>
              );
            })}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button size="compact" onClick={() => void save()} disabled={busy || !dirty || !unlocked} data-testid={`adapter-save-${id}`}>Save</Button>
            <Button size="compact" onClick={() => void test()} disabled={busy || config.secrets_configured.length === 0} data-testid={`adapter-test-${id}`}>Test</Button>
            <Button size="compact" variant="destructive" onClick={() => setRemoving(true)} disabled={busy || !unlocked || !hasSaved(config)} data-testid={`adapter-remove-${id}`}>Remove</Button>
          </div>
          {notice && <p role={notice.ok ? 'status' : 'alert'} className={notice.ok ? 'text-sm text-text-2' : 'break-words text-sm text-danger'} data-testid={`adapter-notice-${id}`}>{notice.text}</p>}
          {tested && <p role="status" className="break-words text-sm"><StatusLabel tone={tested.ok ? 'ok' : 'bad'} testId={`adapter-test-result-${id}`}>{tested.message}</StatusLabel></p>}
          {children}
        </div>
      )}

      <ConfirmDialog
        open={removing}
        onOpenChange={setRemoving}
        title={`Remove ${name} credentials?`}
        description="Its saved settings and keys are deleted from the vault and cannot be brought back."
        confirmLabel="Remove"
        dangerous
        onConfirm={remove}
      />
    </div>
  );
};
