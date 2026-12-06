import React from 'react';
import type { AdapterCapabilities } from '../../lib/types';
import { useUiStore } from '../../stores/uiStore';
import { StatusLabel } from '../app/StatusLabel';
import { PluginsSection } from '../plugins/PluginsSection';
import { Button } from '../ui/button';
import { AdapterRow } from './AdapterRow';
import { SessionToken } from './SessionToken';
import { coverage, coverageText, coversText, sourceState } from './status';
import { SymbolSources } from './SymbolSources';
import type { Adapters } from './useAdapters';
import type { Feeds } from './useFeeds';

interface Props {
  /** Every built-in adapter that serves data, as the registry lists them. Plugins list themselves. */
  sources: AdapterCapabilities[];
  watched: string[];
  adapters: Adapters;
  data: Feeds;
}

/** Where live data comes from: each source and its state, then the source of each watched symbol. */
export const LiveData: React.FC<Props> = ({ sources, watched, adapters, data }) => (
  <div className="flex flex-col gap-8">
    <section aria-labelledby="sources-title">
      <h2 id="sources-title" className="text-xl font-semibold">Sources</h2>
      <ul>
        {sources.map((adapter) => {
          const schema = adapters.schemas.find((s) => s.adapter_id === adapter.id);
          const config = adapters.configOf(adapter.id);
          const connection = adapters.connectionOf(adapter.id);
          const state = sourceState({ adapter, feeds: data.feeds, health: data.health, vault: adapters.vault, schema, config, connection });
          const covered = data.feeds && coverageText(coverage(adapter, data.feeds, watched), watched.length);
          const feed = adapter.market_data!;
          const summary = (
            <div className="min-w-0" data-testid={`data-feed-${feed.feed_id}`}>
              <div className="flex flex-wrap items-center gap-x-3">
                <h3 className="text-sm font-semibold">{feed.feed_name}</h3>
                <span className="text-sm"><StatusLabel tone={state.tone}>{state.word}</StatusLabel></span>
              </div>
              <p className="text-xs text-text-2">
                Quality: {feed.quality}. {coversText(adapter.asset_classes)}.{adapter.maturity === 'experimental' ? ' Experimental.' : ''}
              </p>
              {covered && <p className="text-xs tabular-nums text-text-2">{covered}.</p>}
              {state.detail && <p className="break-words text-xs text-text-2">{state.detail}</p>}
            </div>
          );
          // A pasted session token, for the brokers that hand one out. The capabilities do not say
          // which those are: a connection whose "token" is its API key takes none.
          const pasted = connection && connection.configured && connection.token_field_label && connection.token_field_label !== 'API Key';
          return (
            <li key={adapter.id}>
              {adapter.id === 'zerodha' || !schema ? (
                <div className="flex flex-wrap items-start gap-x-4 gap-y-2 border-b border-border py-3">
                  <div className="min-w-0 flex-1 basis-64">{summary}</div>
                  {adapter.id === 'zerodha'
                    ? <Button size="compact" onClick={() => useUiStore.getState().openConnections('orders')} data-testid="data-zerodha-setup">Set up under Orders</Button>
                    : !adapter.configurable && <span className="text-sm text-text-3">Built in, no setup</span>}
                </div>
              ) : (
                <AdapterRow schema={schema} config={config} vault={adapters.vault} onChanged={adapters.reload} summary={summary}>
                  {pasted && <SessionToken connection={connection} onChanged={adapters.reload} />}
                </AdapterRow>
              )}
            </li>
          );
        })}
      </ul>
      {/* What is above is as tall as it will be once the feeds have been read, or could not be. */}
      <PluginsSection settled={data.feeds !== null || data.error !== null} />
    </section>
    <SymbolSources watched={watched} data={data} />
  </div>
);
