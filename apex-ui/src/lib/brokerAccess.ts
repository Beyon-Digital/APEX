import { useBrokerStore } from '../stores/brokerStore';
import { useCapabilities } from '../stores/capabilityStore';
import type { AdapterCapabilities, BrokerConnectionDto } from './types';

export interface BrokerAccess {
  id: string;
  name: string;
  /** Orders reach a real market. True unless both the connection and the adapter say otherwise. */
  live: boolean;
  /** Why no order may be placed or changed through it; `null` when one may. */
  blocked: string | null;
  adapter: AdapterCapabilities | null;
  connection: BrokerConnectionDto | null;
}

/** Whether orders may go through a broker. Denies unless the adapter positively says yes. */
export function brokerAccess(
  id: string,
  connections: BrokerConnectionDto[],
  capabilities: { status: string; capabilities: AdapterCapabilities[] },
): BrokerAccess {
  const connection = connections.find((c) => c.broker_id === id) ?? null;
  const adapter = capabilities.status === 'ready' ? capabilities.capabilities.find((a) => a.id === id) ?? null : null;
  // Until the adapter is known nothing can be sent, and only the connection says what it looks like.
  const simulated = adapter
    ? adapter.execution?.simulated === true && connection?.mode !== 'live'
    : connection?.mode === 'paper';
  let blocked: string | null = null;
  if (!adapter) {
    blocked = capabilities.status === 'ready' ? 'Orders are disabled: this adapter is not registered.'
      : capabilities.status === 'error' ? 'Orders are disabled until APEX can read what this broker accepts.'
        : 'Checking what this broker accepts.';
  } else if (!adapter.execution || (!simulated && !adapter.live_order_entry.allowed)) {
    blocked = adapter.live_order_entry.blocked_reason ?? 'Live orders are disabled for this broker.';
  }
  blocked ??= connection?.live_blocked_reason ?? null;
  return { id, name: connection?.display_name ?? adapter?.display_name ?? id, live: !simulated, blocked, adapter, connection };
}

/** `brokerAccess` against the current connections and capabilities. */
export function useBrokerAccess(): (id: string) => BrokerAccess {
  const connections = useBrokerStore((s) => s.connections);
  const capabilities = useCapabilities();
  return (id) => brokerAccess(id, connections, capabilities);
}
