import { useEffect, useRef } from 'react';
import { useMarketStore } from '../stores/marketStore';
import { useOrderStore } from '../stores/orderStore';
import { useRiskStore } from '../stores/riskStore';
import { useBrokerStore } from '../stores/brokerStore';
import { useLiveStore } from '../stores/liveStore';
import { subscribeSymbols, unsubscribeSymbols, setSymbolProvider, getOpenOrders, getRiskStatus, getAccountBalance, listBrokerConnections, getLiveStatus } from './tauri';
import { refreshPositions } from './positions';
import { refreshQuotes } from './quotes';
import { isPluginFeed } from './feeds';

const POLL_INTERVAL_MS = 3000;
const PUSHED_QUOTES_REFRESH_MS = 30_000;
const IS_TAURI = typeof window !== 'undefined' && '__TAURI__' in window;

/** Index and macro symbols other panels (ticker tape, Market tab) keep streaming. */
const SHARED_SYMBOLS = new Set(['^GSPC', '^IXIC', '^DJI', '^NSEI', 'BTC-USD', 'ETH-USD', 'GC=F', 'CL=F', 'EURUSD=X', 'USDINR=X']);

/**
 * Hook that initializes data subscriptions and polling on mount.
 * Subscribes to market data for the watchlist, then polls for
 * quotes, positions, orders, and risk status.
 */
export function useDataSync() {
  const watchlist = useMarketStore((s) => s.watchlist);
  const setOrders = useOrderStore((s) => s.setOrders);
  const setAccountBalance = useOrderStore((s) => s.setAccountBalance);
  const clearAccountBalance = useOrderStore((s) => s.clearAccountBalance);
  const setRiskStatus = useRiskStore((s) => s.setStatus);
  const setBrokerConnections = useBrokerStore((s) => s.setConnections);
  const activeBrokerId = useBrokerStore((s) => s.activeBrokerId);
  const setLiveStatus = useLiveStore((s) => s.setStatus);
  const subscribedRef = useRef<Set<string>>(new Set());
  const appliedPrefsRef = useRef<Record<string, string>>({});
  const providerPrefs = useMarketStore((s) => s.providerPrefs);

  // Keep backend subscriptions in step with the watchlist: new symbols are
  // subscribed as they are added, removed ones are released.
  useEffect(() => {
    const subscribed = subscribedRef.current;
    const wanted = new Set(watchlist);
    const added = watchlist.filter((symbol) => !subscribed.has(symbol));
    const removed = [...subscribed].filter((symbol) => !wanted.has(symbol));
    if (added.length > 0) {
      added.forEach((symbol) => subscribed.add(symbol));
      subscribeSymbols(added).catch((err) => {
        // Let the next watchlist change (or reload) retry these symbols.
        added.forEach((symbol) => subscribed.delete(symbol));
        console.warn('[DataSync] subscribe failed:', err);
      });
    }
    if (removed.length > 0) {
      removed.forEach((symbol) => subscribed.delete(symbol));
      // The ticker tape and Market tab share these quotes, and a held position needs its price.
      const held = new Set(useOrderStore.getState().positions.map((position) => position.symbol));
      const releasable = removed.filter((symbol) => !SHARED_SYMBOLS.has(symbol) && !held.has(symbol));
      if (releasable.length > 0) {
        unsubscribeSymbols(releasable).catch((err) => console.warn('[DataSync] unsubscribe failed:', err));
      }
    }
  }, [watchlist]);

  // Read quotes directly. The desktop app pushes changes as they happen, so there this only fills
  // in what is not pushed (a closed market's last price); the browser build has nothing else.
  useEffect(() => {
    let reading = false;
    const poll = async () => {
      if (reading) return;
      reading = true;
      try {
        await refreshQuotes(watchlist);
      } finally {
        reading = false;
      }
    };

    void poll();
    const id = setInterval(() => void poll(), IS_TAURI ? PUSHED_QUOTES_REFRESH_MS : POLL_INTERVAL_MS);
    return () => clearInterval(id);
  }, [watchlist]);

  // Re-apply pinned data feeds (the backend forgets them on restart).
  useEffect(() => {
    const applied = appliedPrefsRef.current;
    const onWatchlist = new Set(useMarketStore.getState().watchlist);
    for (const [symbol, adapter] of Object.entries(providerPrefs)) {
      if (!onWatchlist.has(symbol)) continue; // a stale pin must not re-subscribe a removed symbol
      if (applied[symbol] === adapter) continue;
      applied[symbol] = adapter;
      setSymbolProvider(symbol, adapter).catch((err) => {
        delete applied[symbol];
        console.warn('[DataSync] could not pin data feed:', err);
      });
    }
    for (const symbol of Object.keys(applied)) {
      if (symbol in providerPrefs) continue;
      // A choice of a plugin that is no longer shown must not go on pricing the ticker unseen.
      if (isPluginFeed(applied[symbol])) setSymbolProvider(symbol, null).catch((err) => console.warn('[DataSync] could not unpin data feed:', err));
      delete applied[symbol];
    }
  }, [providerPrefs]);

  // Poll live-trading safeguards (armed state, daily order budget, halt).
  useEffect(() => {
    const poll = async () => {
      try {
        const status = await getLiveStatus();
        if (status && typeof status.armed === 'boolean') setLiveStatus(status);
      } catch {
        // Backend not ready — skip.
      }
    };
    poll();
    const id = setInterval(poll, POLL_INTERVAL_MS);
    return () => clearInterval(id);
  }, [setLiveStatus]);

  // Poll broker readiness and account balance for the active execution broker.
  useEffect(() => {
    const poll = async () => {
      try {
        const connections = await listBrokerConnections();
        if (Array.isArray(connections)) {
          setBrokerConnections(connections);
        }
      } catch {
        // Broker commands not yet available — skip.
      }
    };

    poll();
    const id = setInterval(poll, POLL_INTERVAL_MS);
    return () => clearInterval(id);
  }, [setBrokerConnections]);

  // Poll positions, orders, risk
  useEffect(() => {
    const poll = async () => {
      // On its own, so that the positions panel can say why a read failed.
      void refreshPositions();
      try {
        const [orders, risk, balance] = await Promise.all([
          getOpenOrders(),
          getRiskStatus(),
          getAccountBalance(activeBrokerId).catch(() => null),
        ]);
        if (Array.isArray(orders)) setOrders(orders);
        if (risk && typeof risk.session_pnl === 'number') setRiskStatus(risk);
        if (balance) {
          setAccountBalance(balance);
        } else {
          clearAccountBalance();
        }
      } catch {
        // Not connected to backend yet — skip
      }
    };

    poll();
    const id = setInterval(poll, POLL_INTERVAL_MS);
    return () => clearInterval(id);
  }, [activeBrokerId, clearAccountBalance, setAccountBalance, setOrders, setRiskStatus]);
}
