import React, { useCallback, useEffect, useRef, useState } from 'react';
import * as Tabs from '@radix-ui/react-tabs';
import { ArrowLeft } from 'lucide-react';
import { AdapterManager } from './AdapterManager';
import { ChatGptCard } from './ChatGptCard';
import { DataFeedsOverview } from './DataFeedsOverview';
import { PluginsSection } from '../plugins/PluginsSection';
import { ProviderKeyField } from './ProviderKeyField';
import { VersionHistory } from '../audit/VersionHistory';
import { Button } from '../ui/button';
import { SETTINGS_TABS, type SettingsTab } from '../workspace/settingsSections';
import { useUiStore } from '../../stores/uiStore';
import { useLiveStore } from '../../stores/liveStore';
import { useMarketStore } from '../../stores/marketStore';
import { useBrokerStore } from '../../stores/brokerStore';
import { useSetupStore } from '../../stores/setupStore';
import { clearBrokerSession, getAppSettings, listBrokerConnections, saveAppSettings, setBrokerSession, subscribeSymbols, zerodhaLogin } from '../../lib/tauri';
import { applyAppearance } from '../../lib/appearance';
import type { AppSettingsDto, AppSettingsUpdateDto, BrokerConnectionDto, LlmProviderWriteDto } from '../../lib/types';

const SETTINGS_LABELS: Record<string, string> = {
  paper: 'Paper Trading',
  yahoo_finance: 'Yahoo Finance',
  zerodha: 'Zerodha Kite',
  angel_one: 'Angel One',
  groww: 'Groww',
  robinhood: 'Robinhood',
  sqlite: 'SQLite',
  timescale: 'Timescale / Postgres',
};

function toSettingsDraft(settings: AppSettingsDto): AppSettingsUpdateDto {
  return {
    general: {
      data_dir: settings.general.data_dir,
    },
    market_data: {
      adapter: settings.market_data.adapter,
    },
    execution: {
      adapter: settings.execution.adapter,
    },
    risk: {
      max_daily_loss: settings.risk.max_daily_loss,
      max_order_value: settings.risk.max_order_value,
    },
    storage: {
      backend: settings.storage.backend,
      sqlite_path: settings.storage.sqlite_path,
      postgres_url: settings.storage.postgres_url,
      wal_mode: settings.storage.wal_mode,
      pool_size: settings.storage.pool_size,
    },
    appearance: {
      theme: settings.appearance.theme,
      density: settings.appearance.density,
    },
    llm: {
      active: settings.llm.active,
      providers: settings.llm.providers.map((p) => ({
        id: p.id,
        name: p.name,
        base_url: p.base_url,
        model: p.model,
        api_kind: p.api_kind,
        api_key_env: p.api_key_env,
        max_tokens: p.max_tokens,
      })),
    },
    acp: {
      command: settings.acp.command,
      cwd: settings.acp.cwd,
    },
  };
}

const EMPTY_PROVIDER: LlmProviderWriteDto = {
  id: '',
  name: '',
  base_url: 'https://',
  model: '',
  api_kind: 'chat',
  api_key_env: '',
  max_tokens: 1024,
};

function formatSettingsLabel(value: string) {
  return SETTINGS_LABELS[value] ?? value.replace(/_/g, ' ').replace(/\b\w/g, (char) => char.toUpperCase());
}

/** Both come from `toSettingsDraft` and are edited by spreading, so key order matches. */
const sameDraft = (a: AppSettingsUpdateDto, b: AppSettingsUpdateDto) => JSON.stringify(a) === JSON.stringify(b);

/**
 * Settings, shown in place of the workspace. Always mounted, so unsaved edits are still
 * there after a look at something else; the sections themselves mount only while it is open.
 */
export const SettingsPage: React.FC = () => {
  const open = useUiStore((s) => s.settingsOpen);
  const closeSettings = useUiStore((s) => s.closeSettings);
  const settingsTab = useUiStore((s) => s.settingsTab);
  const setSettingsTab = useUiStore((s) => s.setSettingsTab);
  const watchlist = useMarketStore((s) => s.watchlist);
  const liveStatus = useLiveStore((s) => s.status);
  const [brokerTokens, setBrokerTokens] = useState<Record<string, string>>({});
  const [brokerActionError, setBrokerActionError] = useState<string | null>(null);
  const [brokerBusyId, setBrokerBusyId] = useState<string | null>(null);
  const [kiteToken, setKiteToken] = useState('');
  const [appSettings, setAppSettings] = useState<AppSettingsDto | null>(null);
  const [settingsDraft, setSettingsDraft] = useState<AppSettingsUpdateDto | null>(null);
  const [settingsBusy, setSettingsBusy] = useState(false);
  const [settingsError, setSettingsError] = useState<string | null>(null);
  const [settingsSuccess, setSettingsSuccess] = useState<string | null>(null);
  const brokerConnections = useBrokerStore((s) => s.connections);
  const setBrokerConnections = useBrokerStore((s) => s.setConnections);
  const activeBrokerId = useBrokerStore((s) => s.activeBrokerId);
  const setActiveBrokerId = useBrokerStore((s) => s.setActiveBrokerId);

  const refreshBrokerConnections = useCallback(async () => {
    try {
      const nextConnections = await listBrokerConnections();
      setBrokerConnections(nextConnections);
      setBrokerActionError(null);
    } catch (err) {
      setBrokerActionError(err instanceof Error ? err.message : 'Unable to load broker connections');
    }
  }, [setBrokerConnections]);

  /** The draft as the saved settings would fill it in. */
  const savedDraft = useRef<AppSettingsUpdateDto | null>(null);
  const showSaved = useCallback((next: AppSettingsDto) => {
    savedDraft.current = toSettingsDraft(next);
    setAppSettings(next);
  }, []);

  // Fills the form from what is saved, but never over edits that have not been saved.
  const refreshAppSettings = useCallback(async () => {
    try {
      const next = await getAppSettings();
      const before = savedDraft.current;
      showSaved(next);
      setSettingsDraft((current) => (current && before && !sameDraft(current, before) ? current : toSettingsDraft(next)));
      setSettingsError(null);
    } catch (err) {
      setSettingsError(err instanceof Error ? err.message : 'Unable to load application settings');
    }
  }, [showSaved]);

  // Refresh only the saved state (e.g. "key set" badges), leaving the form alone.
  const refreshSavedSettings = useCallback(async () => {
    try {
      showSaved(await getAppSettings());
    } catch {
      /* the badge simply stays as it was */
    }
  }, [showSaved]);

  useEffect(() => {
    if (open) {
      void refreshBrokerConnections();
      void refreshAppSettings();
      setSettingsSuccess(null);
    }
  }, [open, refreshAppSettings, refreshBrokerConnections]);

  // Focus follows the page in, and goes back where it came from unless it has moved on.
  const heading = useRef<HTMLHeadingElement>(null);
  const returnTo = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (!open) return;
    if (document.activeElement !== heading.current) returnTo.current = document.activeElement as HTMLElement | null;
    heading.current?.focus();
    return () => {
      if (document.activeElement === document.body) returnTo.current?.focus();
    };
  }, [open]);

  const handleBrokerTokenChange = useCallback((brokerId: string, token: string) => {
    setBrokerTokens((current) => ({
      ...current,
      [brokerId]: token,
    }));
  }, []);

  const handleConnectBroker = useCallback(async (brokerId: string) => {
    const token = brokerTokens[brokerId]?.trim();

    if (!token) {
      setBrokerActionError('Enter a live session token before connecting a broker.');
      return;
    }

    setBrokerBusyId(brokerId);
    try {
      await setBrokerSession(brokerId, token);
      await refreshBrokerConnections();
      await subscribeSymbols(watchlist);
      setBrokerTokens((current) => ({ ...current, [brokerId]: '' }));
      setBrokerActionError(null);
    } catch (err) {
      setBrokerActionError(err instanceof Error ? err.message : 'Unable to connect broker');
    } finally {
      setBrokerBusyId(null);
    }
  }, [brokerTokens, refreshBrokerConnections, watchlist]);

  const handleDisconnectBroker = useCallback(async (brokerId: string) => {
    setBrokerBusyId(brokerId);
    try {
      await clearBrokerSession(brokerId);
      await refreshBrokerConnections();
      setBrokerActionError(null);
    } catch (err) {
      setBrokerActionError(err instanceof Error ? err.message : 'Unable to disconnect broker');
    } finally {
      setBrokerBusyId(null);
    }
  }, [refreshBrokerConnections]);

  const handleSaveSettings = useCallback(async () => {
    if (!settingsDraft) {
      return;
    }

    setSettingsBusy(true);
    try {
      const nextSettings = await saveAppSettings(settingsDraft);
      showSaved(nextSettings);
      setSettingsDraft(toSettingsDraft(nextSettings));
      applyAppearance(nextSettings.appearance.theme);
      setSettingsError(null);
      setSettingsSuccess('Settings saved. Appearance applies now; storage and adapter changes apply on restart.');
    } catch (err) {
      setSettingsError(err instanceof Error ? err.message : 'Unable to save application settings');
      setSettingsSuccess(null);
    } finally {
      setSettingsBusy(false);
    }
  }, [settingsDraft, showSaved]);

  const executionBrokers = brokerConnections.filter((broker) => broker.mode === 'paper' || broker.execution_available);

  const handleKiteLogin = useCallback(async () => {
    const token = kiteToken.trim();
    if (!token) {
      setBrokerActionError('Paste the request_token from the Kite login redirect URL.');
      return;
    }
    setBrokerBusyId('zerodha');
    try {
      await zerodhaLogin(token);
      await refreshBrokerConnections();
      await subscribeSymbols(watchlist);
      setKiteToken('');
      setBrokerActionError(null);
    } catch (err) {
      setBrokerActionError(err instanceof Error ? err.message : 'Kite login failed');
    } finally {
      setBrokerBusyId(null);
    }
  }, [kiteToken, refreshBrokerConnections, watchlist]);

  const updateLlmProvider = useCallback((id: string, patch: Partial<LlmProviderWriteDto>) => {
    setSettingsDraft((current) => current ? {
      ...current,
      llm: {
        ...current.llm,
        providers: current.llm.providers.map((p) => (p.id === id ? { ...p, ...patch } : p)),
      },
    } : current);
    setSettingsSuccess(null);
  }, []);

  const addLlmProvider = useCallback(() => {
    setSettingsDraft((current) => {
      if (!current) return current;
      const id = `provider-${current.llm.providers.length + 1}`;
      return {
        ...current,
        llm: {
          ...current.llm,
          providers: [...current.llm.providers, { ...EMPTY_PROVIDER, id, name: id }],
        },
      };
    });
    setSettingsSuccess(null);
  }, []);

  const removeLlmProvider = useCallback((id: string) => {
    setSettingsDraft((current) => {
      if (!current) return current;
      const providers = current.llm.providers.filter((p) => p.id !== id);
      return {
        ...current,
        llm: {
          active: current.llm.active === id ? '' : current.llm.active,
          providers,
        },
      };
    });
    setSettingsSuccess(null);
  }, []);

  const dirty = Boolean(settingsDraft && appSettings && !sameDraft(settingsDraft, toSettingsDraft(appSettings)));

  const discardChanges = () => {
    if (!appSettings) return;
    setSettingsDraft(toSettingsDraft(appSettings));
    // The theme is previewed as it is chosen.
    applyAppearance(appSettings.appearance.theme);
    setSettingsError(null);
    setSettingsSuccess(null);
  };

  if (!open) return null;

  return (
    <section data-testid="settings-panel" aria-labelledby="settings-title" className="absolute inset-0 z-40 flex flex-col bg-bg">
      <header className="flex shrink-0 items-center gap-3 border-b border-border px-4 py-3 md:px-6">
        <Button variant="ghost" size="icon" aria-label="Close settings" title="Back to the workspace" onClick={closeSettings} data-testid="settings-close-x">
          <ArrowLeft size={20} strokeWidth={1.5} aria-hidden="true" />
        </Button>
        <h1 id="settings-title" ref={heading} tabIndex={-1} className="text-2xl font-semibold tracking-heading text-text">Settings</h1>
      </header>
      <Tabs.Root value={settingsTab} onValueChange={(value) => setSettingsTab(value as SettingsTab)} orientation="vertical" className="flex min-h-0 flex-1 flex-col md:flex-row">
        <Tabs.List aria-label="Settings sections" className="flex shrink-0 flex-wrap gap-1 border-b border-border p-2 md:w-56 md:flex-col md:flex-nowrap md:overflow-y-auto md:border-b-0 md:border-r">
          {SETTINGS_TABS.map((tab) => (
            <Tabs.Trigger
              key={tab.id}
              value={tab.id}
              data-testid={`settings-tab-${tab.id}`}
              className="rounded px-3 py-2 text-left text-sm text-text-2 hover:bg-surface-2 hover:text-text data-[state=active]:bg-surface-2 data-[state=active]:font-medium data-[state=active]:text-text"
            >
              {tab.label}
              <span className="hidden text-xs font-normal text-text-3 md:block">{tab.hint}</span>
            </Tabs.Trigger>
          ))}
        </Tabs.List>
        <Tabs.Content value={settingsTab} className="min-h-0 min-w-0 flex-1 overflow-y-auto" data-testid={`settings-pane-${settingsTab}`}>
          <div className="max-w-reading space-y-4 p-4 md:p-6">
                {settingsTab === 'accounts' && (
                  <>
                    <AdapterManager />
                    <details className="border border-[var(--border-color)] bg-surface-0 p-3" data-testid="session-tokens-details">
                      <summary className="cursor-pointer text-xs font-medium text-text-secondary">Session tokens (advanced)</summary>
                      <p className="mt-1 text-[11px] text-text-muted">For brokers that give you a token to paste (Angel One, Groww, Robinhood), or to pick the account new orders use.</p>
                      <div className="mt-3">
              <div data-testid="broker-settings-section">
                <div className="mb-2 flex items-center justify-between">
                  <h4 className="text-xs font-medium text-text-secondary">Session tokens</h4>
                  <button
                    type="button"
                    onClick={() => void refreshBrokerConnections()}
                    className="px-2 py-1 text-[11px] bg-surface-2 hover:bg-surface-3 border border-[var(--border-color)] rounded"
                    data-testid="refresh-broker-connections"
                  >
                    Refresh
                  </button>
                </div>

                <label className="flex flex-wrap items-center justify-between gap-4 text-sm">
                  <span>Active Execution Broker</span>
                  <select
                    value={activeBrokerId}
                    onChange={(e) => setActiveBrokerId(e.target.value)}
                    className="min-w-[220px] px-2 py-1 text-sm bg-surface-0 border border-[var(--border-color)] rounded"
                    data-testid="active-broker-select"
                  >
                    {(executionBrokers.length > 0 ? executionBrokers : [{
                      broker_id: 'paper',
                      display_name: 'Paper Trading',
                      mode: 'paper',
                    } as Pick<BrokerConnectionDto, 'broker_id' | 'display_name' | 'mode'>]).map((broker) => (
                      <option key={broker.broker_id} value={broker.broker_id}>
                        {broker.mode === 'paper' ? 'Paper (Simulated)' : broker.display_name}
                      </option>
                    ))}
                  </select>
                </label>

                {brokerActionError && (
                  <p className="mt-2 text-xs text-bear" data-testid="broker-action-error">
                    {brokerActionError}
                  </p>
                )}

                <div className="mt-3 space-y-3">
                  {brokerConnections.map((broker) => {
                    const statusTone = broker.status === 'connected' || broker.status === 'ready'
                      ? 'border-bull/30 text-bull'
                      : broker.status === 'auth_required' || broker.status === 'not_configured'
                        ? 'border-warning/30 text-warning'
                        : 'border-bear/30 text-bear';

                    return (
                      <div
                        key={broker.broker_id}
                        className="rounded border border-[var(--border-color)] bg-surface-0 p-3"
                        data-testid={`broker-card-${broker.broker_id}`}
                      >
                        <div className="flex items-start justify-between gap-3">
                          <div>
                            <div className="flex items-center gap-2">
                              <span className="text-sm font-medium text-text-primary">{broker.display_name}</span>
                              <span className="rounded bg-surface-2 px-2 py-0.5 text-[10px] uppercase tracking-wide text-text-muted">
                                {broker.mode}
                              </span>
                              {broker.execution_available && (
                                <span className="rounded bg-surface-2 px-2 py-0.5 text-[10px] text-text-muted">Execution</span>
                              )}
                              {broker.market_data_available && (
                                <span className="rounded bg-surface-2 px-2 py-0.5 text-[10px] text-text-muted">Market Data</span>
                              )}
                            </div>
                            <p className="mt-2 text-xs text-text-muted">{broker.message}</p>
                          </div>

                          <span className={`rounded border px-2 py-1 text-[10px] uppercase tracking-wide ${statusTone}`}>
                            {broker.status.replace('_', ' ')}
                          </span>
                        </div>

                        {broker.mode === 'live' && broker.configured ? (
                          <div className="mt-3 flex items-center gap-2">
                            <input
                              type="password"
                              value={brokerTokens[broker.broker_id] ?? ''}
                              onChange={(e) => handleBrokerTokenChange(broker.broker_id, e.target.value)}
                              placeholder={broker.token_field_label || 'Session Token'}
                              className="min-w-0 flex-1 px-3 py-2 text-xs bg-surface-1 border border-[var(--border-color)] rounded"
                              data-testid={`broker-token-${broker.broker_id}`}
                            />
                            <button
                              type="button"
                              onClick={() => void handleConnectBroker(broker.broker_id)}
                              disabled={brokerBusyId === broker.broker_id || !(brokerTokens[broker.broker_id] ?? '').trim()}
                              className="px-3 py-2 text-xs bg-primary-500 hover:bg-primary-600 text-accent-fg rounded disabled:opacity-50"
                              data-testid={`broker-connect-${broker.broker_id}`}
                            >
                              {brokerBusyId === broker.broker_id ? 'Working…' : 'Connect'}
                            </button>
                            <button
                              type="button"
                              onClick={() => void handleDisconnectBroker(broker.broker_id)}
                              disabled={brokerBusyId === broker.broker_id || !broker.authenticated}
                              className="px-3 py-2 text-xs bg-surface-2 hover:bg-surface-3 border border-[var(--border-color)] rounded disabled:opacity-50"
                              data-testid={`broker-disconnect-${broker.broker_id}`}
                            >
                              Disconnect
                            </button>
                          </div>
                        ) : broker.mode === 'live' ? (
                          <p className="mt-3 text-xs text-text-muted">
                            Fill the required `.env` values and restart the desktop app to enable this broker.
                          </p>
                        ) : null}

                        {broker.broker_id === 'zerodha' && broker.configured ? (
                          <div className="mt-2 rounded border border-[var(--border-color)] bg-surface-1 px-3 py-2">
                            <p className="text-[11px] text-text-muted">
                              Kite Connect login: open
                              {' '}<code>https://kite.trade/connect/login?api_key=YOUR_KEY</code>{' '}
                              in a browser, sign in, then paste the <code>request_token</code> from the redirect URL here.
                            </p>
                            <div className="mt-2 flex items-center gap-2">
                              <input
                                type="text"
                                value={kiteToken}
                                onChange={(e) => setKiteToken(e.target.value)}
                                placeholder="request_token"
                                className="min-w-0 flex-1 px-3 py-2 text-xs bg-surface-0 border border-[var(--border-color)] rounded font-mono"
                                data-testid="kite-request-token"
                              />
                              <button
                                type="button"
                                onClick={() => void handleKiteLogin()}
                                disabled={brokerBusyId === 'zerodha' || !kiteToken.trim()}
                                className="px-3 py-2 text-xs bg-primary-500 hover:bg-primary-600 text-accent-fg rounded disabled:opacity-50"
                                data-testid="kite-login"
                              >
                                {brokerBusyId === 'zerodha' ? 'Working…' : 'Kite Login'}
                              </button>
                            </div>
                          </div>
                        ) : null}
                      </div>
                    );
                  })}
                </div>
              </div>
                      </div>
                    </details>
                  </>
                )}

                {settingsTab === 'data' && (
                  <>
                    <div data-testid="market-data-settings-section" className="space-y-3">
                      <div>
                        <h4 className="text-xs font-medium text-text-secondary">Default data provider</h4>
                        <p className="mt-1 text-[11px] text-text-muted">Used for tickers you haven&apos;t pinned. Pin a specific feed for any ticker from the SRC badge in the Watchlist.</p>
                      </div>
                      {settingsDraft ? (
                        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                        <label className="flex flex-col gap-1 text-sm">
                          <span>Preferred Market Data Adapter</span>
                          <select
                            value={settingsDraft.market_data.adapter}
                            onChange={(e) => {
                              setSettingsDraft((current) => current ? {
                                ...current,
                                market_data: { adapter: e.target.value },
                              } : current);
                              setSettingsSuccess(null);
                            }}
                            className="px-3 py-2 text-sm bg-surface-1 border border-[var(--border-color)] rounded"
                            data-testid="settings-market-data-adapter"
                          >
                            {(appSettings?.market_data.available_adapters ?? []).map((adapter) => (
                              <option key={adapter} value={adapter}>
                                {formatSettingsLabel(adapter)}
                              </option>
                            ))}
                          </select>
                        </label>
                        </div>
                      ) : <p className="text-sm text-text-muted">Loading…</p>}
                    </div>
                    <DataFeedsOverview />
                    <PluginsSection />
                  </>
                )}

                {settingsTab === 'ai' && (
                  <>
                    <ChatGptCard />
              {settingsDraft && (
                <div data-testid="llm-settings-section">
                  <div className="mb-2 flex items-center justify-between">
                    <div>
                      <h4 className="text-xs font-medium text-text-secondary">AI Providers</h4>
                      <p className="mt-0.5 text-[11px] text-text-muted">
                        OpenAI-compatible endpoints for the Copilot. Each provider has its own API key field below; keys are stored encrypted in the credential vault.
                      </p>
                      <p className="mt-0.5 text-[11px] text-warning">
                        Copilot prompts and tool results (quotes, positions, orders) are sent to the active provider's endpoint. Only configure providers you trust with your trading data.
                      </p>
                    </div>
                    <button
                      type="button"
                      onClick={addLlmProvider}
                      className="px-2 py-1 text-[11px] bg-surface-2 hover:bg-surface-3 border border-[var(--border-color)] rounded"
                      data-testid="llm-add-provider"
                    >
                      Add Provider
                    </button>
                  </div>

                  <label className="flex flex-wrap items-center justify-between gap-4 text-sm mb-2">
                    <span>Active Provider</span>
                    <select
                      value={settingsDraft.llm.active}
                      onChange={(e) => {
                        setSettingsDraft((current) => current ? {
                          ...current,
                          llm: { ...current.llm, active: e.target.value },
                        } : current);
                        setSettingsSuccess(null);
                      }}
                      className="min-w-[220px] px-2 py-1 text-sm bg-surface-0 border border-[var(--border-color)] rounded"
                      data-testid="llm-active-provider"
                    >
                      <option value="">Legacy [copilot] config</option>
                      {settingsDraft.llm.providers.map((p) => (
                        <option key={p.id} value={p.id}>{p.name || p.id}</option>
                      ))}
                    </select>
                  </label>

                  <div className="space-y-2">
                    {settingsDraft.llm.providers.map((p) => {
                      const persisted = appSettings?.llm.providers.find((x) => x.id === p.id);
                      return (
                        <div
                          key={p.id}
                          className="rounded border border-[var(--border-color)] bg-surface-0 p-3 space-y-2"
                          data-testid={`llm-provider-${p.id}`}
                        >
                          <div className="flex items-center gap-2">
                            <input
                              value={p.name}
                              onChange={(e) => updateLlmProvider(p.id, { name: e.target.value })}
                              placeholder="Display name"
                              className="flex-1 min-w-0 px-2 py-1 text-xs bg-surface-1 border border-[var(--border-color)] rounded"
                              data-testid={`llm-name-${p.id}`}
                            />
                            <select
                              value={p.api_kind}
                              onChange={(e) => updateLlmProvider(p.id, { api_kind: e.target.value })}
                              className="px-2 py-1 text-xs bg-surface-1 border border-[var(--border-color)] rounded"
                              aria-label="API kind"
                              data-testid={`llm-kind-${p.id}`}
                            >
                              <option value="chat">chat/completions</option>
                              <option value="responses">/responses API</option>
                              <option value="acp">ACP agent</option>
                            </select>
                            {persisted && (
                              <span className={`rounded border px-2 py-0.5 text-[10px] uppercase tracking-wide ${persisted.key_configured ? 'border-bull/30 text-bull' : 'border-warning/30 text-warning'}`}>
                                {persisted.key_configured ? 'key set' : 'key missing'}
                              </span>
                            )}
                            <button
                              type="button"
                              onClick={() => removeLlmProvider(p.id)}
                              className="px-2 py-1 text-[11px] text-bear bg-surface-2 hover:bg-surface-3 border border-[var(--border-color)] rounded"
                              data-testid={`llm-remove-${p.id}`}
                            >
                              Remove
                            </button>
                          </div>
                          <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
                            <input
                              value={p.base_url}
                              onChange={(e) => updateLlmProvider(p.id, { base_url: e.target.value })}
                              placeholder="https://openrouter.ai/api/v1"
                              className="px-2 py-1 text-xs bg-surface-1 border border-[var(--border-color)] rounded font-mono"
                              data-testid={`llm-base-url-${p.id}`}
                            />
                            <input
                              value={p.model}
                              onChange={(e) => updateLlmProvider(p.id, { model: e.target.value })}
                              placeholder="model slug"
                              className="px-2 py-1 text-xs bg-surface-1 border border-[var(--border-color)] rounded font-mono"
                              data-testid={`llm-model-${p.id}`}
                            />
                            <ProviderKeyField providerId={p.id} stored={Boolean(persisted?.key_configured)} onChanged={refreshSavedSettings} />
                            <label className="flex items-center gap-2 text-[11px] text-text-muted">Max tokens
                              <input
                              type="number"
                              value={p.max_tokens}
                              min={1}
                              onChange={(e) => updateLlmProvider(p.id, { max_tokens: Math.max(1, Number(e.target.value) || 1024) })}
                              placeholder="max tokens"
                              className="px-2 py-1 text-xs bg-surface-1 border border-[var(--border-color)] rounded"
                              data-testid={`llm-max-tokens-${p.id}`}
                            />
                            </label>
                          </div>
                        </div>
                      );
                    })}
                    {settingsDraft.llm.providers.length === 0 && (
                      <p className="text-xs text-text-muted" data-testid="llm-no-providers">
                        No providers configured. The copilot uses the legacy [copilot] section with the key saved under Accounts &gt; Copilot (OpenRouter).
                      </p>
                    )}
                  </div>

                  <div className="mt-3 rounded border border-[var(--border-color)] bg-surface-0 p-3" data-testid="acp-settings">
                    <h5 className="text-[11px] font-medium text-text-secondary mb-1">ACP Connector</h5>
                    <p className="text-[11px] text-text-muted mb-2">
                      Route an <code>api_kind: acp</code> provider to an external agent/IDE over stdio JSON-RPC
                      (e.g. <code>npx @zed-industries/claude-code-acp</code> or <code>gemini --acp</code>).
                    </p>
                    <div className="grid grid-cols-[2fr_1fr] gap-2">
                      <input
                        value={settingsDraft.acp.command}
                        onChange={(e) => {
                          setSettingsDraft((current) => current ? {
                            ...current,
                            acp: { ...current.acp, command: e.target.value },
                          } : current);
                          setSettingsSuccess(null);
                        }}
                        placeholder="agent command (empty = disabled)"
                        className="px-2 py-1 text-xs bg-surface-1 border border-[var(--border-color)] rounded font-mono"
                        data-testid="acp-command"
                      />
                      <input
                        value={settingsDraft.acp.cwd}
                        onChange={(e) => {
                          setSettingsDraft((current) => current ? {
                            ...current,
                            acp: { ...current.acp, cwd: e.target.value },
                          } : current);
                          setSettingsSuccess(null);
                        }}
                        placeholder="working dir (optional)"
                        className="px-2 py-1 text-xs bg-surface-1 border border-[var(--border-color)] rounded font-mono"
                        data-testid="acp-cwd"
                      />
                    </div>
                  </div>
                </div>
              )}
                  </>
                )}

                {settingsTab === 'trading' && (
                  <div data-testid="trading-settings-section" className="space-y-4">
                    <div className="border border-[var(--border-color)] bg-surface-0 p-3" data-testid="live-summary">
                      <h4 className="text-xs font-medium text-text-secondary">Live trading</h4>
                      <p className="mt-1 text-xs text-text-primary">
                        {liveStatus.armed ? 'ARMED: live orders can be sent.' : 'OFF: live orders are blocked.'}
                        {' '}<span className="text-text-muted">{liveStatus.orders_today} of {liveStatus.max_orders_per_day || '--'} orders today, max {liveStatus.max_qty_per_order || '--'} per order.</span>
                      </p>
                      <p className="mt-1 text-[11px] text-text-muted">It starts OFF at every launch. Use <strong>Live armed / Live off</strong> and <strong>Kill</strong> in the status bar. Caps are set under <code>[live]</code> in <code>{appSettings?.config_path ?? 'config/apex.toml'}</code>; every live order also needs your confirmation.</p>
                    </div>
                    {settingsDraft ? (
                      <>
                        <div>
                          <h4 className="mb-2 text-xs font-medium text-text-secondary">Risk limits</h4>
                          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                        <label className="flex flex-col gap-1 text-sm">
                          <span>Max Daily Loss</span>
                          <input
                            type="number"
                            min={1}
                            value={settingsDraft.risk.max_daily_loss}
                            onChange={(e) => {
                              setSettingsDraft((current) => current ? {
                                ...current,
                                risk: { ...current.risk, max_daily_loss: Number(e.target.value) || 0 },
                              } : current);
                              setSettingsSuccess(null);
                            }}
                            className="px-3 py-2 text-sm bg-surface-1 border border-[var(--border-color)] rounded"
                            data-testid="settings-max-daily-loss"
                          />
                        </label>
                        <label className="flex flex-col gap-1 text-sm">
                          <span>Max Order Value</span>
                          <input
                            type="number"
                            min={1}
                            value={settingsDraft.risk.max_order_value}
                            onChange={(e) => {
                              setSettingsDraft((current) => current ? {
                                ...current,
                                risk: { ...current.risk, max_order_value: Number(e.target.value) || 0 },
                              } : current);
                              setSettingsSuccess(null);
                            }}
                            className="px-3 py-2 text-sm bg-surface-1 border border-[var(--border-color)] rounded"
                            data-testid="settings-max-order-value"
                          />
                        </label>
                          </div>
                          <p className="mt-1 text-[11px] text-text-muted">Orders that would breach these are rejected. Trading halts for the day when the daily loss is reached.</p>
                        </div>
                        <div>
                          <h4 className="mb-2 text-xs font-medium text-text-secondary">Default account</h4>
                          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                        <label className="flex flex-col gap-1 text-sm">
                          <span>Preferred Execution Adapter</span>
                          <select
                            value={settingsDraft.execution.adapter}
                            onChange={(e) => {
                              setSettingsDraft((current) => current ? {
                                ...current,
                                execution: { adapter: e.target.value },
                              } : current);
                              setSettingsSuccess(null);
                            }}
                            className="px-3 py-2 text-sm bg-surface-1 border border-[var(--border-color)] rounded"
                            data-testid="settings-execution-adapter"
                          >
                            {(appSettings?.execution.available_adapters ?? []).map((adapter) => (
                              <option key={adapter} value={adapter}>
                                {formatSettingsLabel(adapter)}
                              </option>
                            ))}
                          </select>
                        </label>
                          </div>
                        </div>
                      </>
                    ) : <p className="text-sm text-text-muted">Loading…</p>}
                  </div>
                )}

                {settingsTab === 'general' && (
                  <>
              <div className="flex flex-wrap items-center justify-between gap-3">
                <p className="text-sm text-text-2">First-run steps: vault, paper or broker, symbols, Trade.</p>
                <Button size="compact" onClick={() => useSetupStore.getState().show()} data-testid="settings-show-setup">Show setup checklist</Button>
              </div>
              {settingsDraft && (
                <div data-testid="appearance-settings-section">
                  <h4 className="text-xs font-medium text-text-secondary mb-2">Appearance</h4>
                  <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                    <label className="flex flex-col gap-1 text-sm">
                      <span>Theme</span>
                      <select
                        value={settingsDraft.appearance.theme === 'terminal' ? 'dark' : settingsDraft.appearance.theme}
                        onChange={(e) => {
                          const theme = e.target.value;
                          setSettingsDraft((current) => current ? {
                            ...current,
                            appearance: { ...current.appearance, theme },
                          } : current);
                          applyAppearance(theme);
                          setSettingsSuccess(null);
                        }}
                        className="px-2 py-1.5 text-sm bg-surface-0 border border-[var(--border-color)] rounded"
                        data-testid="settings-theme"
                      >
                        <option value="system">Match the system</option>
                        <option value="light">Light</option>
                        <option value="dark">Dark</option>
                      </select>
                    </label>
                  </div>
                  <p className="mt-1 text-[11px] text-text-muted">Appearance applies immediately and is saved with the rest of your settings.</p>
                </div>
              )}
                    {appSettings?.runtime_storage_notice && (
                      <div role="alert" data-testid="storage-fallback-notice"
                        className="mb-2 border border-[var(--color-warning,#d9a400)] bg-surface-1 p-2 text-xs text-text-primary">
                        {appSettings.runtime_storage_notice}
                      </div>
                    )}
                    <div className="flex flex-wrap items-center gap-2 border border-[var(--border-color)] bg-surface-0 px-3 py-2 text-xs text-text-muted" data-testid="settings-history-section">
                      <span className="min-w-0 flex-1">Every settings save is kept as a version. Values of keys named like a secret (password, token, api_key) and the password in a URL are stored as &lt;redacted&gt;; every other value is kept as written, so do not put a credential in an ordinary field.</span>
                      <VersionHistory kind="settings" id="config/apex.toml" buttonLabel="Settings history" testId="settings-history-open" />
                    </div>
                    <details className="border border-[var(--border-color)] bg-surface-0 p-3" data-testid="runtime-settings-section">
                      <summary className="cursor-pointer text-xs font-medium text-text-secondary">Storage &amp; runtime (advanced)</summary>
                      <div className="mt-2 flex items-start justify-between gap-4">
                        <p className="text-xs text-text-muted">
                          Saved to <code>{appSettings?.config_path ?? 'config/apex.toml'}</code>; applies after restart. Running on{' '}
                          <span className="text-text-primary">{appSettings ? formatSettingsLabel(appSettings.runtime_storage_backend) : '--'}</span>
                          {' '}(<span className="font-mono">{appSettings?.runtime_storage_target ?? '--'}</span>).
                        </p>
                        <button type="button" onClick={() => void refreshAppSettings()} data-testid="refresh-app-settings"
                          className="shrink-0 px-2 py-1 text-[11px] bg-surface-2 hover:bg-surface-3 border border-[var(--border-color)] rounded">Refresh</button>
                      </div>
                      {settingsDraft ? (
                        <div className="mt-3 space-y-3">
                          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                        <label className="flex flex-col gap-1 text-sm">
                          <span>Data Directory</span>
                          <input
                            type="text"
                            value={settingsDraft.general.data_dir}
                            onChange={(e) => {
                              setSettingsDraft((current) => current ? {
                                ...current,
                                general: { ...current.general, data_dir: e.target.value },
                              } : current);
                              setSettingsSuccess(null);
                            }}
                            className="px-3 py-2 text-sm bg-surface-1 border border-[var(--border-color)] rounded"
                            data-testid="settings-data-dir"
                          />
                        </label>
                        <label className="flex flex-col gap-1 text-sm">
                          <span>Storage Backend</span>
                          <select
                            value={settingsDraft.storage.backend}
                            onChange={(e) => {
                              setSettingsDraft((current) => current ? {
                                ...current,
                                storage: { ...current.storage, backend: e.target.value },
                              } : current);
                              setSettingsSuccess(null);
                            }}
                            className="px-3 py-2 text-sm bg-surface-1 border border-[var(--border-color)] rounded"
                            data-testid="settings-storage-backend"
                          >
                            {(appSettings?.storage.available_backends ?? ['sqlite', 'timescale']).map((backend) => (
                              <option key={backend} value={backend}>
                                {formatSettingsLabel(backend)}
                              </option>
                            ))}
                          </select>
                        </label>
                          </div>
                          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                        <label className="flex flex-col gap-1 text-sm">
                          <span>SQLite Path</span>
                          <input
                            type="text"
                            value={settingsDraft.storage.sqlite_path}
                            onChange={(e) => {
                              setSettingsDraft((current) => current ? {
                                ...current,
                                storage: { ...current.storage, sqlite_path: e.target.value },
                              } : current);
                              setSettingsSuccess(null);
                            }}
                            className="px-3 py-2 text-sm bg-surface-1 border border-[var(--border-color)] rounded"
                            data-testid="settings-sqlite-path"
                          />
                        </label>
                        <label className="flex flex-col gap-1 text-sm">
                          <span>Postgres / Timescale URL</span>
                          <input
                            type="password"
                            value={settingsDraft.storage.postgres_url}
                            onChange={(e) => {
                              setSettingsDraft((current) => current ? {
                                ...current,
                                storage: { ...current.storage, postgres_url: e.target.value },
                              } : current);
                              setSettingsSuccess(null);
                            }}
                            placeholder="postgresql://postgres:postgres@localhost:5432/apex_market"
                            className="px-3 py-2 text-sm bg-surface-1 border border-[var(--border-color)] rounded"
                            data-testid="settings-postgres-url"
                          />
                        </label>
                          </div>
                          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3 items-end">
                        <label className="flex flex-col gap-1 text-sm">
                          <span>Storage Pool Size</span>
                          <input
                            type="number"
                            min={1}
                            value={settingsDraft.storage.pool_size}
                            onChange={(e) => {
                              setSettingsDraft((current) => current ? {
                                ...current,
                                storage: { ...current.storage, pool_size: Math.max(1, Number(e.target.value) || 1) },
                              } : current);
                              setSettingsSuccess(null);
                            }}
                            className="px-3 py-2 text-sm bg-surface-1 border border-[var(--border-color)] rounded"
                            data-testid="settings-storage-pool-size"
                          />
                        </label>
                        <label className="flex items-center gap-2 text-sm pt-6">
                          <input
                            type="checkbox"
                            checked={settingsDraft.storage.wal_mode}
                            onChange={(e) => {
                              setSettingsDraft((current) => current ? {
                                ...current,
                                storage: { ...current.storage, wal_mode: e.target.checked },
                              } : current);
                              setSettingsSuccess(null);
                            }}
                            data-testid="settings-storage-wal-mode"
                          />
                          <span>Enable SQLite WAL mode</span>
                        </label>
                          </div>
                        </div>
                      ) : <p className="mt-2 text-sm text-text-muted">Loading application settings…</p>}
                    </details>
                  </>
                )}
          </div>
        </Tabs.Content>
      </Tabs.Root>
      <footer className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-t border-border px-4 py-3 md:px-6">
        <div className="min-w-0 text-xs" aria-live="polite">
          {settingsError ? (
            <p className="text-danger" data-testid="settings-error">{settingsError}</p>
          ) : dirty ? (
            <p className="font-medium text-text" data-testid="settings-unsaved">You have unsaved changes.</p>
          ) : settingsSuccess ? (
            <p className="text-success" data-testid="settings-success">{settingsSuccess}</p>
          ) : (
            <p className="text-text-3">
              Storage and adapter changes apply after restart (running on <strong className="font-medium text-text">{appSettings ? formatSettingsLabel(appSettings.runtime_storage_backend) : 'current settings'}</strong>). Accounts and API keys apply immediately.
            </p>
          )}
        </div>
        <div className="ml-auto flex shrink-0 gap-2">
          {dirty && <Button variant="ghost" onClick={discardChanges} data-testid="settings-discard">Discard changes</Button>}
          <Button variant="primary" onClick={() => void handleSaveSettings()} disabled={settingsBusy || !settingsDraft} data-testid="save-app-settings">
            {settingsBusy ? 'Saving…' : 'Save settings'}
          </Button>
        </div>
      </footer>
    </section>
  );
};
