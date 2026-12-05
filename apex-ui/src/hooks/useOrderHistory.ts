import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { getOpenOrders, getOrders, subscribeOrderUpdates } from '../lib/tauri';
import { mergeOrders, orderKey } from '../lib/orders';
import type { OrderDto } from '../lib/types';

/** The most `get_orders` returns. */
export const HISTORY_LIMIT = 1000;
/** Events carry the changes; this read only repairs whatever they missed. */
const SAFETY_READ_MS = 10_000;

const message = (err: unknown) => (err instanceof Error ? err.message : String(err));

/** Order history, kept current by the app's order update events. */
export function useOrderHistory() {
  const [read, setRead] = useState<{ orders: OrderDto[]; loaded: boolean; truncated: boolean; error: string | null }>(
    { orders: [], loaded: false, truncated: false, error: null },
  );
  const [events, setEvents] = useState<ReadonlyMap<string, OrderDto>>(new Map());
  const latest = useRef({ started: 0, applied: 0 });

  const refresh = useCallback(async () => {
    const mine = ++latest.current.started;
    try {
      // Working orders are asked for too: a long history must never cut one off.
      const [history, working] = await Promise.all([getOrders(undefined, HISTORY_LIMIT), getOpenOrders()]);
      if (mine < latest.current.applied) return;
      latest.current.applied = mine;
      const orders = mergeOrders(Array.isArray(history) ? history : [], Array.isArray(working) ? working : []);
      setRead({ orders, loaded: true, truncated: history.length >= HISTORY_LIMIT, error: null });
    } catch (err) {
      if (mine < latest.current.applied) return;
      latest.current.applied = mine;
      setRead((current) => ({ ...current, error: message(err) }));
    }
  }, []);

  useEffect(() => {
    const stop = subscribeOrderUpdates((order) => {
      setEvents((current) => {
        const key = orderKey(order);
        const [newest] = mergeOrders(current.has(key) ? [current.get(key)!] : [], [order]);
        return new Map(current).set(key, newest);
      });
    });
    void refresh();
    const timer = setInterval(() => void refresh(), SAFETY_READ_MS);
    return () => { stop(); clearInterval(timer); };
  }, [refresh]);

  const orders = useMemo(() => mergeOrders(read.orders, events.values()), [read.orders, events]);

  return {
    orders,
    loading: !read.loaded && !read.error && orders.length === 0,
    error: read.error,
    truncated: read.truncated,
    refresh,
  };
}
