import { useEffect, useMemo } from 'react';
import { usePolled } from '../../hooks/usePolled';
import { getAdapterConfigs, listAdapterSchemas, listBrokerConnections, vaultStatus } from '../../lib/tauri';
import { useBrokerStore } from '../../stores/brokerStore';
import { useVaultStore } from '../../stores/vaultStore';
import { emptyConfig } from './status';

const POLL_MS = 5000;

async function read() {
  const vaultBefore = useVaultStore.getState().status;
  const [schemas, configs, connections, vault] = await Promise.all([listAdapterSchemas(), getAdapterConfigs(), listBrokerConnections(), vaultStatus()]);
  if (!Array.isArray(schemas) || !Array.isArray(configs) || !Array.isArray(connections)) throw new Error('The app did not list its adapters.');
  return { schemas, configs, connections, vault: vault.status, vaultBefore };
}

function share(data: Awaited<ReturnType<typeof read>>) {
  useBrokerStore.getState().setConnections(data.connections);
  // Not over an unlock or a lock made while this was being read: that would ask for the passphrase again.
  if (useVaultStore.getState().status === data.vaultBefore) useVaultStore.getState().setStatus(data.vault);
}

/** The credential forms, what is saved in each, broker connections and the vault, kept current. */
export function useAdapters() {
  const polled = usePolled(read, POLL_MS, share);
  const connections = useBrokerStore((s) => s.connections);
  const vault = useVaultStore((s) => s.status);
  // Unlocking brings adapters online: read them again at once.
  const { refresh } = polled;
  useEffect(() => { void refresh(); }, [vault, refresh]);
  const configs = useMemo(() => new Map((polled.data?.configs ?? []).map((c) => [c.adapter_id, c])), [polled.data]);
  return {
    loaded: polled.data !== null,
    error: polled.error,
    reload: polled.refresh,
    schemas: polled.data?.schemas ?? [],
    configOf: (id: string) => configs.get(id) ?? emptyConfig(id),
    connectionOf: (id: string) => connections.find((c) => c.broker_id === id),
    vault,
  };
}

export type Adapters = ReturnType<typeof useAdapters>;
