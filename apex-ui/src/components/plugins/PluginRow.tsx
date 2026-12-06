import React, { useId, useMemo, useState } from 'react';
import { ChevronDown, ChevronRight } from 'lucide-react';
import { removePlugin, resetPlugin, setPluginEnabled, setSymbolProvider } from '../../lib/tauri';
import type { PluginViewDto } from '../../lib/types';
import { useMarketStore } from '../../stores/marketStore';
import { ConfirmDialog } from '../app/ConfirmDialog';
import { StatusLabel } from '../app/StatusLabel';
import { Button } from '../ui/button';
import { CredentialForm } from './CredentialForm';
import { Permissions } from './Permissions';
import { SettingsForm } from './SettingsForm';
import { Tickers } from './Tickers';
import { doing, pluginLabel, STATES } from './words';

interface Props {
  plugin: PluginViewDto;
  unlocked: boolean;
  initialized: boolean;
  onChanged: () => Promise<void>;
}

const text = (err: unknown) => (err instanceof Error ? err.message : String(err));
const heading = 'text-sm font-semibold text-text';

/** One installed plugin: its state at a glance, and everything about it when opened. */
export const PluginRow: React.FC<Props> = ({ plugin, unlocked, initialized, onChanged }) => {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [removing, setRemoving] = useState(false);
  const [removeError, setRemoveError] = useState<string | null>(null);
  const prefs = useMarketStore((s) => s.providerPrefs);
  // What was chosen here, and what the app says the plugin is serving, so that nothing it prices is left off the list.
  const pinned = useMemo(
    () => [...new Set([...Object.keys(prefs).filter((symbol) => prefs[symbol] === plugin.feed_id), ...plugin.symbols])].sort(),
    [prefs, plugin.feed_id, plugin.symbols],
  );
  const details = useId();
  const state = STATES[plugin.state] ?? STATES.unusable;

  const act = async (action: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (err) {
      setError(text(err));
    } finally {
      await onChanged();
      setBusy(false);
    }
  };

  const toggle = () => act(async () => {
    await setPluginEnabled(plugin.id, !plugin.enabled);
    useMarketStore.getState().forgetQuotes(pinned);
    // The app forgets choices over a restart; make them again for the feed that is back.
    if (!plugin.enabled) await Promise.all(pinned.map((symbol) => setSymbolProvider(symbol, plugin.feed_id)));
  });

  const remove = async () => {
    setBusy(true);
    setRemoveError(null);
    try {
      await removePlugin(plugin.id);
      const market = useMarketStore.getState();
      pinned.forEach((symbol) => market.setProviderPref(symbol, null));
      market.forgetQuotes(pinned);
      setRemoving(false);
      await onChanged();
    } catch (err) {
      setRemoveError(text(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <li className="flex flex-col gap-2 py-3" data-testid={`plugin-${plugin.id}`}>
      <div className="flex flex-wrap items-start gap-x-3 gap-y-2">
        {/* Reads as the other sources do; it says which tickers it was chosen for, never what it might cover. */}
        <div className="min-w-0 flex-1 basis-64" data-testid={`data-feed-${plugin.feed_id}`}>
          <div className="flex flex-wrap items-center gap-x-3">
            <h4 className="break-words text-sm font-semibold text-text">{pluginLabel(plugin.name)}</h4>
            <span className="text-sm"><StatusLabel tone={state.tone} code={plugin.state} testId={`plugin-state-${plugin.id}`}>{state.label}</StatusLabel></span>
          </div>
          <p className="break-words text-xs text-text-2">Quality: plugin. {plugin.version} by <span className="break-all">{plugin.publisher}</span>.</p>
          <p className="break-words text-xs text-text-2" data-testid={`plugin-doing-${plugin.id}`}>{doing(plugin, pinned)}</p>
        </div>
        <div className="flex shrink-0 flex-wrap gap-2">
          {(plugin.state === 'faulted' || plugin.state === 'unusable') && (
            <Button size="compact" disabled={busy} onClick={() => void act(() => resetPlugin(plugin.id))} data-testid={`plugin-reset-${plugin.id}`}>
              {plugin.state === 'faulted' ? 'Reset' : 'Try again'}
            </Button>
          )}
          <Button size="compact" disabled={busy} onClick={() => void toggle()} aria-label={`${plugin.enabled ? 'Disable' : 'Enable'} ${plugin.name}`} data-testid={`plugin-toggle-${plugin.id}`}>
            {plugin.enabled ? 'Disable' : 'Enable'}
          </Button>
          <Button size="compact" variant="ghost" aria-expanded={open} aria-controls={open ? details : undefined} onClick={() => setOpen(!open)} aria-label={`Details of ${plugin.name}`} data-testid={`plugin-details-${plugin.id}`}>
            {open ? <ChevronDown size={16} strokeWidth={1.5} aria-hidden="true" /> : <ChevronRight size={16} strokeWidth={1.5} aria-hidden="true" />}
            Details
          </Button>
        </div>
      </div>
      {error && <p role="alert" className="break-words text-sm text-danger">{error}</p>}

      {open && (
        <div id={details} className="flex flex-col gap-6 border-l border-border pl-4 pt-2">
          <Tickers plugin={plugin} pinned={pinned} onChanged={onChanged} />

          {plugin.credentials.length > 0 && (
            <section className="flex flex-col gap-4">
              <h5 className={heading}>Stored credentials</h5>
              {plugin.credentials.map((credential) => (
                <CredentialForm key={credential.name} plugin={plugin} credential={credential} unlocked={unlocked} initialized={initialized} onChanged={onChanged} />
              ))}
            </section>
          )}

          <section className="flex flex-col gap-2">
            <h5 className={heading}>Settings</h5>
            <SettingsForm plugin={plugin} onChanged={onChanged} />
          </section>

          <Permissions
            routes={plugin.grant.network.map((n) => ({ scheme: n.scheme ?? 'https', host: n.host, port: n.port ?? (n.scheme === 'http' ? 80 : 443), methods: n.methods, paths: n.paths }))}
            limits={plugin.limits}
            timeframes={plugin.timeframes}
            secrets={plugin.credentials.map((c) => ({ ...c, grant: c.granted ? 'Granted.' : 'Not granted.' }))}
          />

          {(plugin.denials.length > 0 || plugin.rejected.length > 0) && (
            <section className="flex flex-col gap-2" data-testid="plugin-denials">
              <h5 className={heading}>Refused requests</h5>
              <p className="text-sm text-text-2">{plugin.denied} refused since it started. Each distinct one is in the activity log.</p>
              <ul className="flex flex-col gap-1">
                {plugin.denials.slice(-5).map((denial, index) => (
                  <li key={index} className="text-sm text-text-2">
                    <span className="break-all font-mono text-xs text-text">{denial.method} {denial.target}</span>
                    <span className="block break-words">{denial.reason}</span>
                  </li>
                ))}
              </ul>
            </section>
          )}
          {plugin.logs.length > 0 && (
            <details className="text-sm text-text-2" data-testid="plugin-log">
              <summary className="cursor-pointer text-text">What the plugin logged ({plugin.logs.length})</summary>
              <ul className="mt-2">{plugin.logs.map((line, index) => <li key={index} className="break-all font-mono text-xs">{line}</li>)}</ul>
            </details>
          )}

          <section className="flex flex-col gap-2">
            <h5 className={heading}>Package</h5>
            <dl className="flex flex-col gap-1 text-sm">
              <div><dt className="text-text-2">Publisher key fingerprint</dt><dd className="break-words font-mono text-xs text-text">{plugin.fingerprint}</dd></div>
              <div><dt className="text-text-2">Package SHA-256</dt><dd className="break-all font-mono text-xs text-text">{plugin.sha256}</dd></div>
            </dl>
            <div>
              <Button size="compact" variant="destructive" disabled={busy} onClick={() => { setRemoveError(null); setRemoving(true); }} data-testid={`plugin-remove-${plugin.id}`}>Remove plugin</Button>
            </div>
          </section>
        </div>
      )}

      <ConfirmDialog
        open={removing}
        onOpenChange={setRemoving}
        title={`Remove ${plugin.name}?`}
        description="Its package, permissions and stored credentials are deleted, its key is no longer trusted unless another plugin uses it, and its tickers return to automatic."
        confirmLabel="Remove"
        dangerous
        busy={busy}
        error={removeError}
        onConfirm={() => void remove()}
        testIds={{ content: 'plugin-remove-dialog', confirm: 'plugin-remove-confirm' }}
      />
    </li>
  );
};
