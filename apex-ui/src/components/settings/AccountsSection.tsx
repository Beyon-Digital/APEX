import React from 'react';
import { useUiStore, type ConnectionsPart, type ConnectionsTab } from '../../stores/uiStore';
import { ErrorNotice, Skeleton } from '../app/states';
import { AdapterRow } from '../connections/AdapterRow';
import { hasSaved } from '../connections/status';
import { useAdapters } from '../connections/useAdapters';
import { VaultBar } from '../connections/VaultBar';
import { Button } from '../ui/button';

interface LinkProps {
  tab: ConnectionsTab;
  part?: ConnectionsPart;
  label?: string;
  testId?: string;
  children: React.ReactNode;
}

/** Where a thing that used to be set up here is now. */
export const ConnectionsLink: React.FC<LinkProps> = ({ tab, part, label = 'Open Connections', testId = 'settings-open-connections', children }) => (
  <div className="flex flex-wrap items-center gap-3 border-b border-border py-3">
    <p className="min-w-0 flex-1 basis-64 text-sm">{children}</p>
    <Button size="compact" onClick={() => useUiStore.getState().openConnections(tab, part)} data-testid={testId}>{label}</Button>
  </div>
);

/** Settings > Accounts: the vault, the way to Connections, and the AI providers' keys. */
export const AccountsSection: React.FC = () => {
  const adapters = useAdapters();
  const providers = adapters.schemas.filter((s) => s.category === 'llm');
  return (
    <div className="flex flex-col gap-4" data-testid="adapter-manager">
      {/* Settings keeps its own primary action. */}
      <VaultBar onChanged={adapters.reload} secondary />
      <ConnectionsLink tab="orders">Brokers, data sources and the daily Zerodha login are on the Connections screen.</ConnectionsLink>
      <section aria-labelledby="ai-keys-title">
        <h2 id="ai-keys-title" className="text-xl font-semibold">AI provider keys</h2>
        {adapters.error && <ErrorNotice onRetry={() => void adapters.reload()}>Could not read the saved keys: {adapters.error}</ErrorNotice>}
        {!adapters.loaded && !adapters.error && <Skeleton label="Reading saved keys" lines={2} />}
        {providers.map((schema) => {
          const config = adapters.configOf(schema.adapter_id);
          return (
            <AdapterRow key={schema.adapter_id} schema={schema} config={config} vault={adapters.vault} onChanged={adapters.reload} summary={(
              <div>
                <h3 className="text-sm font-semibold">{schema.display_name}</h3>
                <p className="text-xs text-text-2">{hasSaved(config) ? 'Key saved.' : 'No key saved.'}</p>
              </div>
            )} />
          );
        })}
      </section>
    </div>
  );
};
