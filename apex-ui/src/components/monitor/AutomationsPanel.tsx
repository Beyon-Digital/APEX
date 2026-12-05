import { SymbolField } from '../common/SymbolField';
import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  createAutomation,
  deleteAutomation,
  listAutomations,
  listMLModels,
  setAutomationEnabled,
  setAutomationShort,
} from '../../lib/tauri';
import type { AutomationDto, BrokerConnectionDto, MLModelDto } from '../../lib/types';
import { positionState } from './positionState';
import { touchedKey, useArtifactStore } from '../../stores/artifactStore';
import { useBrokerStore } from '../../stores/brokerStore';
import { openItem, useNavStore } from '../../stores/navStore';
import { useOrderStore } from '../../stores/orderStore';
import { DeletedObjects } from '../audit/DeletedObjects';
import { EnableAutomationDialog } from '../run/EnableAutomationDialog';
import { useBrokerAccess } from '../../lib/brokerAccess';
import { useRunStore } from '../../stores/runStore';
import { VersionHistory } from '../audit/VersionHistory';
import { Info } from 'lucide-react';
import { isLiveRule, savedOffMessage } from '../../lib/liveRules';
import { Button } from '../ui/button';

const POLL_MS = 5000;

function fmtInterval(secs: number): string {
  if (secs % 3600 === 0) return `${secs / 3600}h`;
  if (secs % 60 === 0) return `${secs / 60}m`;
  return `${secs}s`;
}

function fmtTime(iso: string | null): string {
  if (!iso) return 'never';
  try {
    return new Date(iso).toLocaleTimeString('en-US', {
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
    });
  } catch {
    return iso;
  }
}

const isLiveBroker = (brokerId: string, connections: BrokerConnectionDto[]): boolean => {
  const conn = connections.find((c) => c.broker_id === brokerId);
  return conn ? conn.mode === 'live' : brokerId !== 'paper';
};

export const AutomationsPanel: React.FC = () => {
  const [rules, setRules] = useState<AutomationDto[]>([]);
  const [models, setModels] = useState<MLModelDto[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [highlightId, setHighlightId] = useState<string | null>(null);
  const [shortBusy, setShortBusy] = useState<string | null>(null);
  const [shortErrors, setShortErrors] = useState<Record<string, string>>({});
  const [resuming, setResuming] = useState<AutomationDto | null>(null);
  /** Something that happened to a rule which the owner did not ask for. */
  const [notice, setNotice] = useState<string | null>(null);
  const access = useBrokerAccess();
  const noteSwitchedOn = useRunStore((s) => s.noteSwitchedOn);
  const positions = useOrderStore((s) => s.positions);
  const connections = useBrokerStore((s) => s.connections);
  const activeBrokerId = useBrokerStore((s) => s.activeBrokerId);
  const automationVersion = useArtifactStore((s) => s.versions.automation);
  const modelVersion = useArtifactStore((s) => s.versions.model);
  const touched = useArtifactStore((s) => s.copilotTouched);
  const dismissTouched = useArtifactStore((s) => s.dismissTouched);
  const navRequest = useNavStore((s) => s.request);
  const clearNav = useNavStore((s) => s.clear);
  const rowRefs = useRef<Record<string, HTMLDivElement | null>>({});
  const handledNavRef = useRef<number | null>(null);

  // form state
  const [name, setName] = useState('');
  const [symbol, setSymbol] = useState('');
  const [modelId, setModelId] = useState('');
  const [intervalSecs, setIntervalSecs] = useState('300');
  const [quantity, setQuantity] = useState('1');
  const [threshold, setThreshold] = useState('0.5');
  const [brokerId, setBrokerId] = useState('paper');
  const [allowShort, setAllowShort] = useState(false);

  const formBroker = brokerId.trim() || 'paper';
  const formCanShort = connections.find((c) => c.broker_id === formBroker)?.can_short ?? false;
  const formShort = allowShort && formCanShort;

  const refresh = useCallback(async (): Promise<AutomationDto[] | null> => {
    try {
      const [r, m] = await Promise.all([listAutomations(), listMLModels()]);
      setRules(r);
      setModels(m.filter((x) => x.status === 'completed'));
      setError(null);
      return r;
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      return null;
    }
  }, []);

  // Rules also change by themselves (last run, orders today), hence the slow poll; creations,
  // deletions and new models arrive through the artifact counters below.
  useEffect(() => {
    const id = setInterval(() => void refresh(), POLL_MS);
    return () => clearInterval(id);
  }, [refresh]);

  // Initial load, and again whenever an automation or a model is created, changed or deleted.
  useEffect(() => {
    void refresh();
  }, [refresh, automationVersion, modelVersion]);

  // Keep the dropdown on a model that exists: pick the first when empty, move off a deleted one.
  useEffect(() => {
    if (models.length === 0) {
      if (modelId) setModelId('');
    } else if (!models.some((m) => m.model_id === modelId)) {
      setModelId(models[0].model_id);
    }
  }, [models, modelId]);

  // "Open" from the Copilot / Activity: scroll to the rule and highlight it briefly.
  useEffect(() => {
    if (!navRequest || navRequest.kind !== 'automation') return;
    if (handledNavRef.current === navRequest.nonce) return;
    handledNavRef.current = navRequest.nonce;
    const { id, nonce } = navRequest;
    if (!id) { clearNav(nonce); return; }
    void refresh().then((list) => {
      clearNav(nonce);
      if (!list?.some((r) => r.id === id)) return;
      setHighlightId(id);
      dismissTouched('automation', id);
    });
  }, [navRequest, clearNav, refresh, dismissTouched]);

  useEffect(() => {
    if (!highlightId) return;
    rowRefs.current[highlightId]?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
    const timer = setTimeout(() => setHighlightId(null), 2500);
    return () => clearTimeout(timer);
  }, [highlightId]);

  const submit = useCallback(
    async (e: React.FormEvent) => {
      e.preventDefault();
      if (busy) return;
      setBusy(true);
      setError(null);
      setNotice(null);
      try {
        const created = await createAutomation({
          name: name.trim() || `${modelId} on ${symbol}`,
          kind: 'model_signal',
          symbol: symbol.trim().toUpperCase(),
          model_id: modelId,
          interval_secs: Math.max(30, parseInt(intervalSecs, 10) || 300),
          quantity: parseFloat(quantity) || 1,
          threshold: Math.min(1, Math.max(0, parseFloat(threshold) || 0.5)),
          broker_id: formBroker,
          allow_short: formShort,
        });
        if (!created.enabled) setNotice(savedOffMessage(created.name));
        setName('');
        setSymbol('');
        await refresh();
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        setBusy(false);
      }
    },
    [busy, name, symbol, modelId, intervalSecs, quantity, threshold, formBroker, formShort, refresh],
  );

  const toggle = useCallback(
    async (id: string, enabled: boolean) => {
      try {
        await setAutomationEnabled(id, !enabled);
        if (!enabled) noteSwitchedOn(id);
        await refresh();
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      }
    },
    [refresh, noteSwitchedOn],
  );

  const toggleShort = useCallback(
    async (rule: AutomationDto) => {
      setShortBusy(rule.id);
      setShortErrors((e) => Object.fromEntries(Object.entries(e).filter(([id]) => id !== rule.id)));
      try {
        const after = await setAutomationShort(rule.id, !rule.allow_short);
        if (rule.enabled && !after.enabled) {
          setNotice(`${rule.name} was switched off: allowing shorts changes what a live rule may do. Resume it once you have checked it.`);
        }
        await refresh();
      } catch (e) {
        const message = e instanceof Error ? e.message : String(e);
        setShortErrors((all) => ({ ...all, [rule.id]: message }));
      } finally {
        setShortBusy(null);
      }
    },
    [refresh],
  );

  const remove = useCallback(
    async (id: string) => {
      try {
        await deleteAutomation(id);
        await refresh();
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      }
    },
    [refresh],
  );

  const inputCls =
    'px-2 py-1 text-xs bg-surface-0 border border-[var(--border-color)] rounded text-text-primary focus:border-accent focus:outline-none';

  return (
    <div className="h-full flex flex-col overflow-auto" data-testid="automations-panel">
      <div className="px-3 py-2 border-b border-[var(--border-color)]">
        <div className="text-xs font-semibold text-text-primary uppercase tracking-wider">
          Automations
        </div>
        <div className="text-[11px] text-text-muted mt-0.5">
          Scheduled rules run a model's signal and route orders through the risk engine.
          Live brokers require <span className="font-mono">[automations] allow_live_trading</span> in config.
        </div>
      </div>

      {error && (
        <div className="mx-3 mt-2 px-3 py-2 text-xs text-bear bg-bear/10 border border-bear/30 rounded" data-testid="automations-error">
          {error}
        </div>
      )}

      {notice && (
        <div role="status" className="mx-3 mt-2 flex items-center gap-2 rounded border border-border bg-surface px-3 py-2 text-xs text-text" data-testid="automations-notice">
          <Info size={16} strokeWidth={1.5} className="shrink-0" aria-hidden="true" />
          <span className="min-w-0 flex-1 break-words">{notice}</span>
          <Button size="compact" variant="ghost" onClick={() => setNotice(null)}>Dismiss</Button>
        </div>
      )}

      <form onSubmit={(e) => void submit(e)} className="px-3 py-2 border-b border-[var(--border-color)] grid grid-cols-2 gap-2" data-testid="automation-form">
        <input className={inputCls} placeholder="Name (optional)" value={name} onChange={(e) => setName(e.target.value)} data-testid="automation-name" />
        <SymbolField className={inputCls} placeholder="Symbol *" value={symbol} onChange={setSymbol} required testId="automation-symbol" />
        <select className={inputCls} value={modelId} onChange={(e) => setModelId(e.target.value)} required aria-label="Model" data-testid="automation-model">
          {models.length === 0 && <option value="">— train a model first (ML Workbench) —</option>}
          {models.map((m) => (
            <option key={m.model_id} value={m.model_id}>
              {m.model_id} ({m.algorithm})
            </option>
          ))}
        </select>
        <input className={inputCls} placeholder="Interval secs" value={intervalSecs} onChange={(e) => setIntervalSecs(e.target.value)} title="Interval between runs (min 30s)" data-testid="automation-interval" />
        <input className={inputCls} placeholder="Qty" value={quantity} onChange={(e) => setQuantity(e.target.value)} title="Order quantity" data-testid="automation-qty" />
        <input className={inputCls} placeholder="Prob threshold 0–1" value={threshold} onChange={(e) => setThreshold(e.target.value)} title="Minimum model confidence to place the order" data-testid="automation-threshold" />
        <input className={inputCls} placeholder="Broker (default paper)" value={brokerId} onChange={(e) => setBrokerId(e.target.value)} data-testid="automation-broker" />
        <div className="col-span-2">
          <label className={`flex items-center gap-2 text-[11px] ${formCanShort ? 'text-text-secondary' : 'text-text-muted'}`}>
            <input type="checkbox" checked={formShort} disabled={!formCanShort} onChange={(e) => setAllowShort(e.target.checked)} data-testid="automation-allow-short" />
            Allow shorting
          </label>
          <div className="text-[10px] text-text-muted" data-testid="automation-short-help">
            {formCanShort
              ? 'A down signal opens a short instead of only exiting a long.'
              : `${formBroker} cannot short. Live shorting needs allow_live_shorting in config and an adapter that supports it.`}
          </div>
          {formShort && isLiveBroker(formBroker, connections) && (
            <div className="text-[11px] text-warning" data-testid="automation-short-live-warning">Live shorting needs allow_live_shorting in config and live trading armed.</div>
          )}
        </div>
        <button type="submit" disabled={busy || !symbol.trim() || !modelId} className="px-2 py-1 text-xs font-mono rounded bg-surface-2 text-accent hover:underline disabled:opacity-50" data-testid="automation-create">
          {busy ? 'Creating…' : 'Create rule'}
        </button>
      </form>

      <div className="flex-1 px-3 py-2 space-y-1.5">
        {rules.length === 0 ? (
          <div className="text-xs text-text-muted py-6 text-center" data-testid="automations-empty">
            No automations yet — create one above, or ask the copilot to set one up.
          </div>
        ) : (
          rules.map((r) => (
            <div
              key={r.id}
              ref={(el) => { rowRefs.current[r.id] = el; }}
              className={`rounded border bg-surface-1 px-3 py-2 transition-colors ${
                highlightId === r.id ? 'border-accent shadow-[0_0_0_1px_var(--color-accent)]' : 'border-[var(--border-color)]'
              }`}
              data-testid="automation-row"
              data-rule-id={r.id}
              data-highlighted={highlightId === r.id ? 'true' : 'false'}
            >
              <div className="flex items-center justify-between gap-2">
                <div className="min-w-0">
                  <div className="flex items-center gap-2">
                    <span className={`inline-block h-1.5 w-1.5 rounded-full ${r.enabled ? 'bg-bull' : 'bg-text-muted'}`} />
                    <span className="text-xs font-medium text-text-primary truncate">{r.name}</span>
                    <span className="text-[10px] font-mono text-text-muted uppercase">{r.kind}</span>
                    <span
                      className={`shrink-0 border px-1 text-[9px] font-semibold uppercase tracking-wider ${r.allow_short ? 'border-warning/50 bg-warning/10 text-warning' : 'border-[var(--border-color)] bg-surface-2 text-text-muted'}`}
                      data-testid="automation-short-badge" data-short={r.allow_short}
                    >
                      {r.allow_short ? 'Long & short' : 'Long only'}
                    </span>
                    {r.allow_short && isLiveBroker(r.broker_id, connections) && (
                      <span
                        className="shrink-0 border border-bear/50 bg-bear/10 px-1 text-[9px] font-semibold uppercase tracking-wider text-bear"
                        title="Live shorting needs allow_live_shorting in config and live trading armed"
                        data-testid="automation-short-live-chip"
                      >
                        Live shorting: needs allow_live_shorting in config and live trading armed
                      </span>
                    )}
                    {touched[touchedKey('automation', r.id)] !== undefined && (
                      <button
                        type="button"
                        onClick={() => dismissTouched('automation', r.id)}
                        title="Created by the Copilot. Click to dismiss."
                        className="shrink-0 border border-accent/60 bg-surface-2 px-1 text-[9px] font-semibold uppercase tracking-wider text-accent"
                        data-testid="automation-copilot-badge"
                      >
                        Created by Copilot
                      </button>
                    )}
                  </div>
                  <div className="mt-0.5 text-[11px] font-mono text-text-secondary">
                    {r.model_id} on {r.symbol} · every {fmtInterval(r.interval_secs)} · qty {r.quantity} @ {r.broker_id} · p≥{r.threshold}
                  </div>
                  <div className="mt-0.5 text-[10px] text-text-muted font-mono truncate">
                    last run: {fmtTime(r.last_run_at)}
                    {r.last_result ? ` — ${r.last_result}` : ''}
                  </div>
                  {(() => {
                    const state = positionState(r, positions, activeBrokerId);
                    return state && (
                      <div className="mt-0.5 text-[10px] font-mono text-text-muted" data-testid="automation-position" data-state={state}>
                        position: <span className={state === 'long' ? 'text-bull' : state === 'short' ? 'text-bear' : ''}>{state}</span>
                      </div>
                    );
                  })()}
                  {shortErrors[r.id] && (
                    <div className="mt-0.5 text-[11px] text-bear" data-testid="automation-short-error">{shortErrors[r.id]}</div>
                  )}
                </div>
                <div className="flex items-center gap-1 shrink-0">
                  {r.model_id && (
                    <button
                      onClick={() => openItem('model', r.model_id)}
                      className="px-2 py-0.5 text-[10px] font-mono rounded border border-[var(--border-color)] text-text-secondary hover:border-accent hover:text-accent"
                      title={`Open ${r.model_id} in the ML Workbench`}
                      data-testid="automation-open-model"
                    >
                      Open model
                    </button>
                  )}
                  <button
                    onClick={() => void toggleShort(r)}
                    disabled={shortBusy === r.id}
                    className="px-2 py-0.5 text-[10px] font-mono rounded border border-[var(--border-color)] text-text-secondary hover:border-accent hover:text-accent disabled:opacity-50"
                    title={r.allow_short ? 'Back to long only' : 'Let a down signal open a short'}
                    data-testid="automation-short-toggle"
                  >
                    {r.allow_short ? 'Long only' : 'Allow shorting'}
                  </button>
                  <button
                    // A live rule orders without asking once on, so switching it on asks first.
                    onClick={() => { if (!r.enabled && isLiveRule(r)) setResuming(r); else void toggle(r.id, r.enabled); }}
                    disabled={!r.enabled && isLiveRule(r) && Boolean(access(r.broker_id).blocked)}
                    title={!r.enabled && isLiveRule(r) ? access(r.broker_id).blocked ?? undefined : undefined}
                    className={`px-2 py-0.5 text-[10px] font-mono rounded border disabled:opacity-50 ${
                      r.enabled
                        ? 'border-warning/40 text-warning hover:bg-warning/10'
                        : 'border-bull/40 text-bull hover:bg-bull/10'
                    }`}
                    data-testid="automation-toggle"
                  >
                    {r.enabled ? 'Pause' : 'Resume'}
                  </button>
                  <button
                    onClick={() => void remove(r.id)}
                    className="px-2 py-0.5 text-[10px] font-mono rounded border border-bear/40 text-bear hover:bg-bear/10"
                    data-testid="automation-delete"
                    title="The rule stops and leaves the list. Its history is kept and it can be restored."
                  >
                    Delete (history is kept)
                  </button>
                  <VersionHistory
                    kind="automation" id={r.id} testId={`audit-history-open-automation-${r.id}`} onRestored={() => void refresh()}
                    className="px-2 py-0.5 text-[10px] font-mono rounded border border-[var(--border-color)] text-text-secondary hover:border-accent hover:text-accent"
                  />
                </div>
              </div>
            </div>
          ))
        )}
        <div className="px-3 pb-3"><DeletedObjects kind="automation" onRestored={() => void refresh()} /></div>
      </div>
      {resuming && (
        <EnableAutomationDialog
          key={resuming.id}
          rule={resuming}
          current={rules.find((r) => r.id === resuming.id)}
          onClose={() => setResuming(null)}
          onSwitchedOn={() => void refresh()}
        />
      )}
    </div>
  );
};
