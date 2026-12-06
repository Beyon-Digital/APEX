import React from 'react';
import { brokerAccess } from '../../lib/brokerAccess';
import { useBrokerStore } from '../../stores/brokerStore';
import { useCapabilities, useCapabilityStore } from '../../stores/capabilityStore';
import { useMarketStore } from '../../stores/marketStore';
import { useUiStore, type ConnectionsTab } from '../../stores/uiStore';
import { Page } from '../app/Page';
import { ErrorNotice, Skeleton } from '../app/states';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '../ui/tabs';
import { LiveData } from './LiveData';
import { OrdersView } from './OrdersView';
import { dataAnswer } from './status';
import { useAdapters } from './useAdapters';
import { useFeeds } from './useFeeds';
import { VaultBar } from './VaultBar';

/** Where orders go, in one line. */
function useOrdersAnswer(): string {
  const connections = useBrokerStore((s) => s.connections);
  const activeId = useBrokerStore((s) => s.activeBrokerId);
  const capabilities = useCapabilities();
  const access = brokerAccess(activeId, connections, capabilities);
  if (capabilities.status !== 'ready') return capabilities.status === 'error' ? 'Not known' : 'Reading accounts…';
  if (access.blocked) return `${access.name} cannot take orders`;
  if (!access.live) return `${access.name}, simulated`;
  return `${access.name}, live${access.connection?.authenticated ? '' : ', not logged in'}`;
}

const TAB = 'flex h-auto min-w-0 flex-col items-start gap-1 border border-border px-3 py-2 text-left data-[state=active]:border-accent';

const Content: React.FC = () => {
  const tab = useUiStore((s) => s.connectionsTab);
  const setTab = useUiStore((s) => s.setConnectionsTab);
  const watched = useMarketStore((s) => s.watchlist);
  const capabilities = useCapabilities();
  const adapters = useAdapters();
  const data = useFeeds(watched);
  const orders = useOrdersAnswer();

  const error = adapters.error ?? (capabilities.status === 'error' ? capabilities.error : null);
  const ready = adapters.loaded && capabilities.status === 'ready';
  const retry = () => {
    if (capabilities.status === 'error') void useCapabilityStore.getState().load();
    void adapters.reload();
  };
  const views: { id: ConnectionsTab; label: string; answer: string }[] = [
    { id: 'data', label: 'Live data', answer: dataAnswer(data.feeds, data.error !== null, watched) },
    { id: 'orders', label: 'Orders', answer: orders },
  ];

  return (
    <div className="min-h-0 flex-1 overflow-y-auto" data-testid="connections-scroll">
      <div className="flex max-w-content flex-col gap-4 p-4 md:p-6">
        <VaultBar onChanged={adapters.reload} />
        <Tabs value={tab} onValueChange={(value) => setTab(value as ConnectionsTab)} className="flex flex-col gap-6">
          <TabsList aria-label="Connections" className="grid grid-cols-2 gap-2">
            {views.map((view) => (
              <TabsTrigger key={view.id} value={view.id} className={TAB} data-testid={`connections-tab-${view.id}`}>
                <span className="font-semibold text-text">{view.label}</span>
                <span className="block w-full truncate text-xs font-normal text-text-2" title={view.answer} data-testid={`connections-answer-${view.id}`}>{view.answer}</span>
              </TabsTrigger>
            ))}
          </TabsList>
          {error && (
            <ErrorNotice onRetry={retry} testId="connections-error" retryTestId="connections-retry">Could not read the connections: {error}</ErrorNotice>
          )}
          {!ready ? (
            error ? null : <Skeleton label="Reading connections" lines={6} />
          ) : (
            <>
              <TabsContent value="data">
                <LiveData sources={capabilities.capabilities.filter((a) => a.market_data !== null)} watched={watched} adapters={adapters} data={data} />
              </TabsContent>
              <TabsContent value="orders">
                <OrdersView adapters={adapters} health={data.health} />
              </TabsContent>
            </>
          )}
        </Tabs>
        <p className="text-xs text-text-3">Custom adapters cannot be added from the app yet.</p>
      </div>
    </div>
  );
};

/** Where live data comes from, where orders go, and how to change either. */
export const ConnectionsPage: React.FC = () => {
  const open = useUiStore((s) => s.page === 'connections');
  const close = useUiStore((s) => s.closePage);
  if (!open) return null;
  return (
    <Page title="Connections" onClose={close} closeLabel="Close connections" testId="connections-page" closeTestId="connections-close">
      <Content />
    </Page>
  );
};
