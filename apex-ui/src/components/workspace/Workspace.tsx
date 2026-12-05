import { CopilotTile } from '../copilot/CopilotTile';
import { ActivityPanel } from '../activity/ActivityPanel';
import { CopilotSidePanel } from '../copilot/CopilotSidePanel';
import { SymbolField } from '../common/SymbolField';
import React, { useCallback, useEffect, useRef, useState } from 'react';
import { Watchlist } from '../trading/Watchlist';
import { DataBrowser } from '../trading/DataBrowser';
import { OrderEntry } from '../trading/OrderEntry';
import { PositionsPanel } from '../trading/PositionsPanel';
import { CandleChart } from '../charts/CandleChart';
import { MLWorkbench } from '../ml/MLWorkbench';
import { HealthMonitor } from '../monitor/HealthMonitor';
import { AutomationsPanel } from '../monitor/AutomationsPanel';
import { RunPanel } from '../run/RunPanel';
import { NotebookEditor } from './NotebookEditor';
import { NewsPanel } from '../news/NewsPanel';
import { OrderBlotter } from '../trading/OrderBlotter';
import { OrderBookPanel } from '../charts/OrderBookPanel';
import { GraphPanel } from '../graph/GraphPanel';
import { ScannerPanel } from '../scanner/ScannerPanel';
import { MarketOverview } from '../market/MarketOverview';
import { AnalyticsPanel } from '../quant/AnalyticsPanel';
import { BacktestPanel } from '../strategy/BacktestPanel';
import { ErrorBoundary } from '../common/ErrorBoundary';
import { addAlert, getAlertRules, removeAlert } from '../../lib/tauri';
import { SettingsPage } from '../settings/SettingsPage';
import { AREAS, areaOfTab } from './areas';
import { withLayoutUndo } from '../../lib/layoutUndo';
import { Sidebar } from './Sidebar';
import { useUiStore } from '../../stores/uiStore';
import { DeletedObjects } from '../audit/DeletedObjects';
import { VersionHistory } from '../audit/VersionHistory';
import type { AlertRuleDto } from '../../lib/types';
import { useMarketStore } from '../../stores/marketStore';
import { useArtifactStore } from '../../stores/artifactStore';
import { useWorkspaceStore } from '../../stores/workspaceStore';
import { VALID_TABS, type CenterTab } from './workspaceTabs';
import { TiledWorkspace } from './TiledWorkspace';
import type { PanelId, TileItem } from './panels';

// The locally bundled code editor is sizeable; load it when the strategy
// workspace is first opened while keeping it mounted across tab changes.
const StrategyIDE = React.lazy(() => import('../strategy/StrategyIDE').then((module) => ({ default: module.StrategyIDE })));

type AlertCondition = 'price_above' | 'price_below';


function buildAlertRulePayload(symbol: string, condition: AlertCondition, value: string) {
  const threshold = Number(value);

  switch (condition) {
    case 'price_below':
      return {
        PriceBelow: {
          symbol,
          threshold,
        },
      };
    case 'price_above':
    default:
      return {
        PriceAbove: {
          symbol,
          threshold,
        },
      };
  }
}

function formatAlertRule(ruleJson: string) {
  try {
    const parsed = JSON.parse(ruleJson) as Record<string, any>;

    if (parsed.PriceAbove) {
      return `${parsed.PriceAbove.symbol} price above ${parsed.PriceAbove.threshold}`;
    }
    if (parsed.PriceBelow) {
      return `${parsed.PriceBelow.symbol} price below ${parsed.PriceBelow.threshold}`;
    }
    if (parsed.VwapCross) {
      return `${parsed.VwapCross.symbol} crossed VWAP`;
    }
    if (parsed.DailyPnl) {
      return `Daily P&L below ${parsed.DailyPnl.threshold}`;
    }
  } catch {
    // Fall back to raw JSON if the payload is malformed.
  }

  return ruleJson;
}

export const Workspace: React.FC = () => {
  const watchlist = useMarketStore((s) => s.watchlist);
  // Until a symbol is chosen, the first one on the watchlist as it was at start.
  const [firstSymbol] = useState(watchlist[0] ?? 'RELIANCE.NS');
  const selectedSymbol = useWorkspaceStore((s) => s.selectedSymbol) ?? firstSymbol;
  const setSelectedSymbol = useWorkspaceStore((s) => s.setSelectedSymbol);
  const dialog = useUiStore((s) => s.dialog);
  const openDialog = useUiStore((s) => s.openDialog);
  const closeDialog = useUiStore((s) => s.closeDialog);
  const settingsOpen = useUiStore((s) => s.settingsOpen);
  const openSettings = useUiStore((s) => s.openSettings);
  const closeSettings = useUiStore((s) => s.closeSettings);
  const [layoutName, setLayoutName] = useState('');
  const [saveConfirmation, setSaveConfirmation] = useState(false);
  const [loadConfirmation, setLoadConfirmation] = useState(false);
  const [centerTab, setCenterTab] = useState<CenterTab>(() => useWorkspaceStore.getState().lastTab);
  // The Build sections and Running take the whole canvas: no watchlist or positions beside them.
  const wholeView = centerTab === 'strategy' || centerTab === 'backtest' || centerTab === 'ml' || centerTab === 'running';
  const [strategyOpened, setStrategyOpened] = useState(false);
  useEffect(() => { if (centerTab === 'strategy') setStrategyOpened(true); }, [centerTab]);

  const viewMode = useWorkspaceStore((s) => s.viewMode);
  const setViewMode = useWorkspaceStore((s) => s.setViewMode);
  const ensureTile = useWorkspaceStore((s) => s.ensureTile);
  const setTiles = useWorkspaceStore((s) => s.setTiles);
  const saveLayout = useWorkspaceStore((s) => s.saveLayout);
  const loadLayout = useWorkspaceStore((s) => s.loadLayout);
  const layouts = useWorkspaceStore((s) => s.layouts);

  // In tiles mode a tab opens (or highlights) its panel instead of replacing the view.
  const selectTab = useCallback((tab: CenterTab) => {
    useUiStore.getState().closeSettings();
    setCenterTab(tab);
    const store = useWorkspaceStore.getState();
    store.setLastTab(tab);
    // Each area keeps its own layout; switching first, so the panel is added where it belongs.
    const area = areaOfTab(tab);
    if (area) store.showArea(area);
    if (store.viewMode === 'tiles') ensureTile(tab);
  }, [ensureTile]);

  const toggleCopilot = useWorkspaceStore((s) => s.toggleCopilot);
  const copilotSideOpen = useWorkspaceStore((s) => s.copilotSideOpen);
  const copilotShown = useWorkspaceStore((s) =>
    s.viewMode === 'focus' ? s.copilotSideOpen : s.tiles.some((t) => t.i === 'copilot'));

  // Ctrl/Cmd+Shift+A toggles the Copilot, even while typing or inside the code editor.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.shiftKey && !event.altKey && event.key.toLowerCase() === 'a') {
        event.preventDefault();
        event.stopPropagation();
        useWorkspaceStore.getState().toggleCopilot();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, []);

  // Showing the Copilot or switching view changes the workspace, so go back to it.
  const shownAs = `${viewMode}:${copilotShown}`;
  const lastShownAs = useRef(shownAs);
  useEffect(() => {
    if (lastShownAs.current === shownAs) return;
    lastShownAs.current = shownAs;
    useUiStore.getState().closeSettings();
  }, [shownAs]);

  // React to CommandBar dispatches
  const commandSymbol = useWorkspaceStore((s) => s.commandSymbol);
  const commandTab = useWorkspaceStore((s) => s.commandTab);
  const setCommandSymbol = useWorkspaceStore((s) => s.setCommandSymbol);
  const setCommandTab = useWorkspaceStore((s) => s.setCommandTab);

  useEffect(() => {
    if (commandSymbol) {
      useUiStore.getState().closeSettings();
      setSelectedSymbol(commandSymbol);
      setCommandSymbol(null);
    }
  }, [commandSymbol, setCommandSymbol, setSelectedSymbol]);

  useEffect(() => {
    if (!commandTab) return;
    if (commandTab === 'copilot') {
      // Never a centre tab: a tile in tiles mode, the docked side panel in focus mode.
      useWorkspaceStore.getState().showCopilot();
    } else if ((VALID_TABS as readonly string[]).includes(commandTab)) {
      selectTab(commandTab as CenterTab);
    }
    setCommandTab(null);
  }, [commandTab, selectTab, setCommandTab]);

  const handleSaveLayout = () => {
    if (layoutName.trim()) {
      saveLayout(layoutName.trim(), { selectedSymbol, viewMode, tiles: useWorkspaceStore.getState().tiles, timestamp: Date.now() });
      setLayoutName('');
      closeDialog();
      setSaveConfirmation(true);
      setTimeout(() => setSaveConfirmation(false), 3000);
    }
  };

  const handleLoadLayout = (name: string) => {
    const layout = loadLayout(name);
    if (layout?.config?.selectedSymbol) {
      setSelectedSymbol(layout.config.selectedSymbol as string);
    }
    const savedTiles = layout?.config?.tiles;
    if (Array.isArray(savedTiles) && savedTiles.length > 0) {
      withLayoutUndo(`Layout “${name}” loaded`, () => setTiles(savedTiles as TileItem[]));
    }
    if (layout?.config?.viewMode === 'tiles' || layout?.config?.viewMode === 'focus') {
      setViewMode(layout.config.viewMode);
    }
    closeDialog();
    closeSettings();
    setLoadConfirmation(true);
    setTimeout(() => setLoadConfirmation(false), 3000);
  };

  const renderPanel = (id: PanelId, symbol: string): React.ReactNode => {
    switch (id) {
      case 'watchlist': return <Watchlist onSelectSymbol={setSelectedSymbol} selectedSymbol={selectedSymbol} />;
      case 'chart': return <CandleChart symbol={symbol} />;
      case 'orders': return <OrderEntry defaultSymbol={symbol} />;
      case 'positions': return <PositionsPanel />;
      case 'alerts': return <div className="h-full overflow-y-auto p-2"><AlertConsole /></div>;
      case 'blotter': return <OrderBlotter />;
      case 'book': return <OrderBookPanel key={symbol} defaultSymbol={symbol} />;
      case 'news': return <NewsPanel />;
      case 'scanner': return <ScannerPanel />;
      case 'graph': return <GraphPanel />;
      case 'analytics': return <AnalyticsPanel defaultSymbol={symbol} />;
      case 'backtest': return <BacktestPanel defaultSymbol={symbol} />;
      case 'market': return <MarketOverview />;
      case 'running': return <RunPanel />;
      case 'automations': return <AutomationsPanel />;
      case 'data': return <DataBrowser defaultSymbol={symbol} />;
      case 'notebook': return <NotebookEditor />;
      case 'ml': return <MLWorkbench />;
      case 'health': return <HealthMonitor />;
      case 'copilot': return <CopilotTile />;
      case 'activity': return <ActivityPanel />;
      case 'strategy':
        return (
          <React.Suspense fallback={<div className="p-4 text-xs text-text-muted">Loading strategy workspace…</div>}>
            <StrategyIDE defaultSymbol={symbol} />
          </React.Suspense>
        );
      default: return null;
    }
  };

  return (
    <div className="flex flex-col h-full">
      {/* Save Layout Dialog */}
      {dialog === 'save-layout' && (
        <div className="absolute inset-0 bg-scrim/50 flex items-center justify-center z-50">
          <div className="bg-surface-1 border border-[var(--border-color)] rounded-lg p-4 w-96">
            <h3 className="text-sm font-medium mb-3">Save Workspace Layout</h3>
            <input
              type="text"
              value={layoutName}
              onChange={(e) => setLayoutName(e.target.value)}
              onKeyDown={(e) => e.key === 'Enter' && handleSaveLayout()}
              placeholder="Layout name"
              className="w-full px-3 py-2 text-sm bg-surface-0 border border-[var(--border-color)] rounded mb-3"
              data-testid="layout-name-input"
              autoFocus
            />
            <div className="flex justify-end gap-2">
              <button
                onClick={() => closeDialog()}
                className="px-3 py-1 text-xs bg-surface-2 hover:bg-surface-3 border border-[var(--border-color)] rounded"
              >
                Cancel
              </button>
              <button
                onClick={handleSaveLayout}
                className="px-3 py-1 text-xs bg-primary-500 hover:bg-primary-600 text-accent-fg rounded"
                data-testid="confirm-save-layout"
              >
                Save
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Load Layout Dialog */}
      {dialog === 'load-layout' && (
        <div className="absolute inset-0 bg-scrim/50 flex items-center justify-center z-50">
          <div className="bg-surface-1 border border-[var(--border-color)] rounded-lg p-4 w-96">
            <h3 className="text-sm font-medium mb-3">Load Workspace Layout</h3>
            <div className="space-y-2 mb-3 max-h-64 overflow-auto">
              {layouts.length === 0 ? (
                <p className="text-sm text-text-muted">No saved layouts</p>
              ) : (
                layouts.map((layout) => (
                  <button
                    key={layout.name}
                    onClick={() => handleLoadLayout(layout.name)}
                    className="w-full px-3 py-2 text-sm text-left bg-surface-2 hover:bg-surface-3 border border-[var(--border-color)] rounded"
                    data-testid={`layout-item-${layout.name}`}
                  >
                    {layout.name}
                  </button>
                ))
              )}
            </div>
            <div className="flex justify-end">
              <button
                onClick={() => closeDialog()}
                className="px-3 py-1 text-xs bg-surface-2 hover:bg-surface-3 border border-[var(--border-color)] rounded"
              >
                Cancel
              </button>
            </div>
          </div>
        </div>
      )}


      <div className="flex min-h-0 flex-1">
      <Sidebar
        current={centerTab}
        onSelect={selectTab}
        copilotShown={copilotShown}
        onToggleCopilot={toggleCopilot}
        tiled={viewMode === 'tiles'}
        onToggleView={() => setViewMode(viewMode === 'tiles' ? 'focus' : 'tiles')}
        onSaveLayout={() => openDialog('save-layout')}
        onLoadLayout={() => openDialog('load-layout')}
        onSettings={() => openSettings()}
        notice={
          <>
            {saveConfirmation && <p className="px-2 py-1 text-xs text-success" data-testid="layout-save-confirmation">Layout saved successfully</p>}
            {loadConfirmation && <p className="px-2 py-1 text-xs text-success" data-testid="layout-load-confirmation">Layout loaded successfully</p>}
          </>
        }
      />
      <div className="relative flex min-h-0 min-w-0 flex-1 flex-col">
      {/* Hidden rather than unmounted behind settings, so panels keep their size and state. */}
      <div className={`isolate flex min-h-0 flex-1 flex-col ${settingsOpen ? 'invisible' : ''}`}>
      {viewMode === 'tiles' && <TiledWorkspace renderPanel={renderPanel} selectedSymbol={selectedSymbol} />}

      {/* Main Workspace Grid (focus mode) */}
      {viewMode === 'focus' && (
      <div className="flex min-h-0 flex-1" data-testid="focus-layout">
      <div className="min-h-0 min-w-0 flex-1 grid grid-cols-12 gap-1 p-1 bg-surface-0" data-testid="workspace-panel">
        {/* Left: Watchlist */}
        <div className={`${wholeView ? 'hidden' : centerTab === 'chart' ? 'col-span-3 2xl:col-span-2' : 'col-span-3'} bg-surface-1 rounded-lg overflow-hidden border border-[var(--border-color)]`}>
          <Watchlist onSelectSymbol={setSelectedSymbol} selectedSymbol={selectedSymbol} />
        </div>

        {/* Center: chart, research, or other workspace sections */}
        <div className={`${wholeView ? 'col-span-12' : centerTab === 'chart' ? 'col-span-5 xl:col-span-6 2xl:col-span-7' : 'col-span-6'} flex min-h-0 min-w-0 flex-col gap-1`}>
          <div className={centerTab === 'strategy' ? 'flex flex-1 min-h-0 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden' : 'hidden'}>
            {(strategyOpened || centerTab === 'strategy') && <ErrorBoundary label="Strategy IDE"><React.Suspense fallback={<div className="p-4 text-xs text-text-muted">Loading strategy workspace…</div>}><StrategyIDE defaultSymbol={selectedSymbol} /></React.Suspense></ErrorBoundary>}
          </div>
          <ErrorBoundary key={centerTab} label={AREAS.flatMap((area) => area.tabs).find((t) => t.id === centerTab)?.label ?? 'Panel'}>
          {centerTab === 'chart' ? (
            <div className="flex-1 min-h-0 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <CandleChart symbol={selectedSymbol} />
            </div>
          ) : centerTab === 'strategy' ? (
            null
          ) : centerTab === 'ml' ? (
            <div className="flex-1 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <MLWorkbench />
            </div>
          ) : centerTab === 'blotter' ? (
            <div className="flex-1 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <OrderBlotter />
            </div>
          ) : centerTab === 'book' ? (
            <div className="flex-1 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <OrderBookPanel defaultSymbol={selectedSymbol} />
            </div>
          ) : centerTab === 'news' ? (
            <div className="flex-1 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <NewsPanel />
            </div>
          ) : centerTab === 'scanner' ? (
            <div className="flex-1 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <ScannerPanel />
            </div>
          ) : centerTab === 'graph' ? (
            <div className="flex-1 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <GraphPanel />
            </div>
          ) : centerTab === 'analytics' ? (
            <div className="flex-1 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <AnalyticsPanel defaultSymbol={selectedSymbol} />
            </div>
          ) : centerTab === 'backtest' ? (
            <div className="flex-1 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <BacktestPanel defaultSymbol={selectedSymbol} />
            </div>
          ) : centerTab === 'market' ? (
            <div className="flex-1 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <MarketOverview />
            </div>
          ) : centerTab === 'running' ? (
            <div className="flex-1 overflow-hidden rounded-lg border border-border bg-surface">
              <RunPanel />
            </div>
          ) : centerTab === 'automations' ? (
            <div className="flex-1 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <AutomationsPanel />
            </div>
          ) : centerTab === 'data' ? (
            <div className="flex-1 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <DataBrowser defaultSymbol={selectedSymbol} />
            </div>
          ) : centerTab === 'notebook' ? (
            <div className="flex-1 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <NotebookEditor />
            </div>
          ) : centerTab === 'activity' ? (
            <div className="flex-1 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <ActivityPanel />
            </div>
          ) : (
            <div className="flex-1 bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <HealthMonitor />
            </div>
          )}
          </ErrorBoundary>
        </div>

        {/* Right: order ticket beside the chart, then positions and alerts */}
        {/* Wider beside the chart in a small window, so the ticket and positions stay readable. */}
        <div className={`${wholeView ? 'hidden' : centerTab === 'chart' ? 'col-span-4 xl:col-span-3 flex' : 'col-span-3 flex'} min-h-0 flex-col gap-1`}>
          {centerTab === 'chart' && (
            <div className="h-[min(26rem,60%)] min-h-0 shrink bg-surface-1 rounded-lg border border-[var(--border-color)] overflow-hidden">
              <OrderEntry defaultSymbol={selectedSymbol} />
            </div>
          )}
          <div className="flex-1 min-h-40 bg-surface-1 rounded-lg overflow-hidden border border-[var(--border-color)]">
            <PositionsPanel />
          </div>
          <div className={`${centerTab === 'chart' ? 'h-[min(10rem,20%)]' : 'h-52'} shrink-0 bg-surface-1 rounded-lg border border-[var(--border-color)] p-3 overflow-y-auto`}>
            <AlertConsole />
          </div>
        </div>
      </div>
      {copilotSideOpen && <ErrorBoundary label="Copilot"><CopilotSidePanel /></ErrorBoundary>}
      </div>
      )}
      </div>
      <SettingsPage />
      </div>
      </div>
    </div>
  );
};

const AlertConsole: React.FC = () => {
  const [rules, setRules] = useState<AlertRuleDto[]>([]);
  const [showCreateAlert, setShowCreateAlert] = useState(false);
  const [alertSymbol, setAlertSymbol] = useState('');
  const [alertCondition, setAlertCondition] = useState<AlertCondition>('price_above');
  const [alertValue, setAlertValue] = useState('');
  const [isLoading, setIsLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const refreshRules = useCallback(async () => {
    setIsLoading(true);
    try {
      const nextRules = await getAlertRules();
      setRules(Array.isArray(nextRules) ? nextRules : []);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Unable to load alerts');
    } finally {
      setIsLoading(false);
    }
  }, []);

  useEffect(() => {
    void refreshRules();
  }, [refreshRules]);

  // Something else changed the rules (Copilot added, deleted or restored one): the activity counter moves,
  // so reload quietly, without the loading state, and keep what is shown if the reload fails.
  const activityVersion = useArtifactStore((s) => s.activityVersion);
  const firstActivityVersion = useRef(activityVersion);
  useEffect(() => {
    if (activityVersion === firstActivityVersion.current) return;
    let stale = false;
    getAlertRules()
      .then((next) => { if (!stale && Array.isArray(next)) setRules(next); })
      .catch(() => { /* the list shown stays; the next change or a manual action reloads it */ });
    return () => { stale = true; };
  }, [activityVersion]);

  const handleCreateAlert = useCallback(async () => {
    const symbol = alertSymbol.trim().toUpperCase();

    if (symbol && alertValue) {
      const ruleId = `alert_${Date.now()}`;
      const payload = buildAlertRulePayload(symbol, alertCondition, alertValue);

      try {
        await addAlert(ruleId, JSON.stringify(payload));
        await refreshRules();
        setError(null);
      } catch (err) {
        setError(
          err instanceof Error ? err.message
          : typeof err === 'string' ? err
          : 'Unable to save alert',
        );
        return;
      }

      setAlertSymbol('');
      setAlertValue('');
      setShowCreateAlert(false);
    }
  }, [alertCondition, alertSymbol, alertValue, refreshRules]);

  const handleRemoveAlert = useCallback(async (ruleId: string) => {
    try {
      const removed = await removeAlert(ruleId);
      if (removed) {
        setRules((current) => current.filter((rule) => rule.id !== ruleId));
      }
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Unable to remove alert');
    }
  }, []);

  return (
    <div className="h-full flex flex-col">
      <div className="flex items-center justify-between mb-2">
        <span className="text-sm font-medium text-text-secondary">Alerts</span>
        <div className="flex items-center gap-1">
        <DeletedObjects kind="alert" onRestored={() => void refreshRules()} className="text-[11px]" />
        <button
          onClick={() => setShowCreateAlert(!showCreateAlert)}
          className="text-xs px-2 py-0.5 bg-primary-500 hover:bg-primary-600 text-accent-fg rounded"
          data-testid="create-alert-button"
        >
          +
        </button>
        </div>
      </div>

      {showCreateAlert && (
        <div className="mb-2 p-2 border border-[var(--border-color)] rounded space-y-1">
          <SymbolField
            value={alertSymbol}
            onChange={setAlertSymbol}
            placeholder="Symbol"
            className="w-full px-2 py-1 text-xs bg-surface-0 border border-[var(--border-color)] rounded"
            testId="alert-symbol-input"
          />
          <select
            value={alertCondition}
            onChange={(e) => setAlertCondition(e.target.value as AlertCondition)}
            className="w-full px-2 py-1 text-xs bg-surface-0 border border-[var(--border-color)] rounded"
            aria-label="Alert condition"
            data-testid="alert-condition-select"
          >
            <option value="price_above">Price Above</option>
            <option value="price_below">Price Below</option>
          </select>
          <input
            type="number"
            value={alertValue}
            onChange={(e) => setAlertValue(e.target.value)}
            placeholder="Value"
            className="w-full px-2 py-1 text-xs bg-surface-0 border border-[var(--border-color)] rounded"
            aria-label="Alert value"
            data-testid="alert-value-input"
          />
          <button
            onClick={handleCreateAlert}
            className="w-full px-2 py-1 text-xs bg-primary-500 hover:bg-primary-600 text-accent-fg rounded"
            data-testid="alert-save-button"
          >
            Save
          </button>
        </div>
      )}

      <div className="flex-1 overflow-y-auto text-xs font-mono text-text-muted" role="region" aria-label="Active alerts" tabIndex={0}>
        {error ? (
          <p className="text-bear">{error}</p>
        ) : isLoading ? (
          <p>Loading alerts…</p>
        ) : rules.length === 0 ? (
          <p>No active alerts. A deleted alert keeps its history; use Show deleted to restore it.</p>
        ) : (
          rules.map((rule) => (
            <div key={rule.id} className="mb-2 flex items-start justify-between gap-2" data-testid="alert-item">
              <div className="min-w-0">
                <div className="truncate">{formatAlertRule(rule.rule)}</div>
                <div className="text-[10px] text-text-muted/70">{rule.id}</div>
              </div>
              <div className="flex shrink-0 items-center gap-1.5">
                <VersionHistory kind="alert" id={rule.id} testId={`alert-history-${rule.id}`} onRestored={() => void refreshRules()} />
                <button
                  type="button"
                  onClick={() => void handleRemoveAlert(rule.id)}
                  className="text-[10px] text-bear hover:brightness-125"
                  title="Deleting an alert stops it. Its history is kept and you can restore it from Show deleted."
                  data-testid={`alert-remove-${rule.id}`}
                >
                  Delete
                </button>
              </div>
            </div>
          ))
        )}
      </div>
    </div>
  );
};
