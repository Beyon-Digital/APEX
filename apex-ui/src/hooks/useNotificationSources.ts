import { useEffect } from 'react';
import { isAutomationReport } from '../lib/alerts';
import { getOrders, subscribeAlertFired } from '../lib/tauri';
import type { OrderDto } from '../lib/types';
import { useAlertHistoryStore } from '../stores/alertHistoryStore';
import { useNotificationStore } from '../stores/notificationStore';
import { useRiskStore } from '../stores/riskStore';

const ORDER_POLL_MS = 3_000;

const orderKey = (order: OrderDto) => `${order.broker_id}|${order.id}`;
const describe = (order: OrderDto) => `${order.side.toUpperCase()} ${order.quantity} ${order.symbol} on ${order.broker_id}`;

function announce(order: OrderDto) {
  const { notify } = useNotificationStore.getState();
  if (order.status === 'Rejected') {
    notify({ title: 'Order rejected', detail: `${describe(order)}. ${order.rejection_reason ?? 'No reason was given.'}`, tone: 'danger', goTo: 'blotter' });
  } else if (order.status === 'Filled') {
    notify({ title: 'Order filled', detail: `${describe(order)} at ${order.avg_price}`, tone: 'success', goTo: 'blotter' });
  }
}

/** Turn order outcomes, risk halts and fired alerts into notifications. Mount once. */
export function useNotificationSources() {
  // Orders: compare each read with the last. The first read only records what already happened.
  useEffect(() => {
    let seen: Map<string, string> | null = null;
    let stopped = false;
    let reading = false;
    const read = async () => {
      if (reading) return;
      reading = true;
      try {
        const orders = await getOrders(undefined, 100);
        if (stopped || !Array.isArray(orders)) return;
        const next = new Map(orders.map((order) => [orderKey(order), order.status]));
        if (seen) {
          for (const order of [...orders].reverse()) {
            if (seen.get(orderKey(order)) !== order.status) announce(order);
          }
        }
        seen = next;
      } catch {
        // the next read tries again
      } finally {
        reading = false;
      }
    };
    void read();
    const timer = setInterval(() => void read(), ORDER_POLL_MS);
    return () => { stopped = true; clearInterval(timer); };
  }, []);

  // A halt, however it came about.
  useEffect(() => useRiskStore.subscribe((state, previous) => {
    if (state.status.is_halted && !previous.status.is_halted) {
      useNotificationStore.getState().notify({
        title: 'Trading halted',
        detail: state.status.halt_reason ?? 'The risk engine stopped new orders.',
        tone: 'danger',
        goTo: 'health',
      });
    }
  }), []);

  // Alerts that fired: keep them, and say so. Automation run reports share the event.
  useEffect(() => subscribeAlertFired((alert) => {
    const { notify } = useNotificationStore.getState();
    const tone = alert.severity === 'Critical' ? 'danger' : 'info';
    if (isAutomationReport(alert)) {
      notify({ title: 'Automation', detail: alert.message, tone, goTo: 'running' });
      return;
    }
    useAlertHistoryStore.getState().record(alert);
    notify({ title: 'Alert', detail: alert.message, tone, goTo: 'alerts' });
  }), []);
}
