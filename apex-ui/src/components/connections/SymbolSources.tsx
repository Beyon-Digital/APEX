import React, { useState } from 'react';
import { Plug } from 'lucide-react';
import { isPluginFeed } from '../../lib/feeds';
import { pinFeed } from '../../lib/pinFeed';
import type { FeedOptionDto, PluginViewDto, SymbolFeedDto } from '../../lib/types';
import { useUiStore } from '../../stores/uiStore';
import { useWorkspaceStore } from '../../stores/workspaceStore';
import { EmptyState, ErrorNotice, Skeleton } from '../app/states';
import { usePluginStore } from '../plugins/pluginStore';
import { pluginLabel } from '../plugins/words';
import { Button } from '../ui/button';
import { Checkbox } from '../ui/checkbox';
import { Select } from '../ui/select';
import { feedName } from './status';
import type { Feeds } from './useFeeds';

const AUTOMATIC = 'auto';
const NAMED = 5;

const usable = (option: FeedOptionDto | undefined) => Boolean(option?.supports && option.ready);
const whyNot = (option: FeedOptionDto) => (!option.supports ? ' (does not cover)' : !option.ready ? ' (not connected)' : '');

/** Said under a chosen plugin: that it is one, and why it is sending nothing when it is not. */
function pluginMark(feed: SymbolFeedDto, id: string, plugins: PluginViewDto[]) {
  const option = feed.options.find((o) => o.adapter_id === id);
  if (usable(option)) return 'Plugin';
  if (option) return 'Plugin, not sending';
  return plugins.find((p) => p.feed_id === id)?.enabled === false ? 'Plugin, disabled' : 'Plugin, not available';
}

const list = (symbols: string[]) => (symbols.length <= NAMED ? symbols.join(', ') : `${symbols.slice(0, NAMED).join(', ')} and ${symbols.length - NAMED} more`);

/** Every source any watched symbol lists, each once. */
function allSources(feeds: SymbolFeedDto[]) {
  const found = new Map<string, { id: string; name: string; ready: boolean }>();
  for (const feed of feeds) {
    for (const o of feed.options) found.set(o.adapter_id, { id: o.adapter_id, name: o.name, ready: o.ready });
  }
  return [...found.values()];
}

/** A chosen source the app does not offer now, such as a plugin that was disabled. */
function absentName(id: string, plugins: PluginViewDto[]) {
  if (!isPluginFeed(id)) return `${id} (not connected)`;
  const plugin = plugins.find((p) => p.feed_id === id);
  if (!plugin) return `${id} (plugin, not available)`;
  return `${plugin.name} (plugin, ${plugin.enabled ? 'not available' : 'disabled'})`;
}

function showWatchlist() {
  useUiStore.getState().closePage();
  const workspace = useWorkspaceStore.getState();
  workspace.setCommandTab('chart');
  if (workspace.viewMode === 'tiles') workspace.ensureTile('watchlist');
  useUiStore.getState().askToAddSymbol();
}

/** Which source each watched symbol uses, changed one at a time or several at once. */
export const SymbolSources: React.FC<{ watched: string[]; data: Feeds }> = ({ watched, data }) => {
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [source, setSource] = useState(AUTOMATIC);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<string | null>(null);
  const [failed, setFailed] = useState<{ message: string; retry: () => void } | null>(null);
  const plugins = usePluginStore((s) => s.list?.plugins);

  const rows = (data.feeds ?? []).filter((feed) => watched.includes(feed.symbol));
  const selected = rows.filter((feed) => picked.has(feed.symbol));
  const sources = allSources(rows);

  /** `adapterId` for each of `targets`; those it cannot serve are left alone and named. */
  const apply = async (targets: SymbolFeedDto[], adapterId: string) => {
    setBusy(true);
    setDone(null);
    setFailed(null);
    const automatic = adapterId === AUTOMATIC;
    const taking = automatic ? targets : targets.filter((feed) => usable(feed.options.find((o) => o.adapter_id === adapterId)));
    const skipped = targets.filter((feed) => !taking.includes(feed));
    const refused: { symbol: string; message: string }[] = [];
    for (const feed of taking) {
      try {
        await pinFeed(feed.symbol, automatic ? null : adapterId, feed.preferred);
      } catch (err) {
        refused.push({ symbol: feed.symbol, message: err instanceof Error ? err.message : String(err) });
      }
    }
    await data.reload();
    setBusy(false);
    if (refused.length > 0) {
      const left = targets.filter((feed) => refused.some((r) => r.symbol === feed.symbol));
      setFailed({ message: `Could not set ${list(refused.map((r) => r.symbol))}: ${refused[0].message}`, retry: () => void apply(left, adapterId) });
    }
    if (targets.length > 1) {
      const count = taking.length - refused.length;
      const plugin = plugins?.find((p) => p.feed_id === adapterId);
      const name = automatic ? 'Automatic' : plugin ? pluginLabel(plugin.name) : feedName(rows, adapterId);
      const skip = skipped.length === 0 ? ''
        : ` Skipped ${list(skipped.map((f) => f.symbol))}: ${skipped.every((f) => !f.options.find((o) => o.adapter_id === adapterId)?.supports) ? 'it does not cover them.' : 'it cannot serve them now.'}`;
      setDone(`${name} chosen for ${count} symbol${count === 1 ? '' : 's'}.${skip}`);
    }
  };

  const toggle = (symbol: string, on: boolean) => setPicked((before) => {
    const next = new Set(before);
    if (on) next.add(symbol);
    else next.delete(symbol);
    return next;
  });

  return (
    <section aria-labelledby="symbol-sources-title" className="flex flex-col gap-2">
      <div>
        <h2 id="symbol-sources-title" className="text-xl font-semibold">Source for each symbol</h2>
        <p className="text-sm text-text-2">Automatic takes the best connected source, never a plugin. A chosen source is used while it is sending prices.</p>
      </div>

      {data.error && <ErrorNotice onRetry={() => void data.reload()} testId="symbol-sources-error" retryTestId="symbol-sources-retry">Could not read data sources: {data.error}</ErrorNotice>}

      {watched.length === 0 ? (
        <EmptyState message="Your watchlists are empty." actionLabel="Add a symbol" onAction={showWatchlist} />
      ) : data.feeds === null ? (
        data.error ? null : <Skeleton label="Reading data sources" />
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <label className="flex min-w-0 items-center gap-2 text-sm font-medium">
              Source for ticked
              <Select size="compact" value={source} onChange={(e) => setSource(e.target.value)} className="w-56 font-normal" data-testid="bulk-source">
                <option value={AUTOMATIC}>Automatic</option>
                {sources.map((s) => <option key={s.id} value={s.id} disabled={!s.ready}>{s.ready ? s.name : `${s.name} (not connected)`}</option>)}
              </Select>
            </label>
            <Button size="compact" disabled={busy || selected.length === 0} onClick={() => void apply(selected, source)} data-testid="bulk-apply">
              {selected.length === 0 ? 'Apply' : `Apply to ${selected.length}`}
            </Button>
          </div>
          {done && <p role="status" className="break-words text-sm text-text-2" data-testid="bulk-result">{done}</p>}
          {failed && <ErrorNotice onRetry={failed.retry} testId="symbol-sources-error">{failed.message}</ErrorNotice>}
          <div className="overflow-x-auto">
            <table className="w-full text-left text-sm" data-testid="symbol-table">
              <thead className="text-xs text-text-3">
                <tr className="border-b border-border">
                  <th scope="col" className="w-8 py-2 pr-2 font-medium">
                    <Checkbox aria-label="Tick every symbol" data-testid="symbol-select-all"
                      checked={rows.length > 0 && selected.length === rows.length}
                      onChange={(e) => setPicked(new Set(e.target.checked ? rows.map((f) => f.symbol) : []))} />
                  </th>
                  <th scope="col" className="py-2 pr-4 font-medium">Symbol</th>
                  <th scope="col" className="py-2 pr-4 font-medium">Serving now</th>
                  <th scope="col" className="py-2 font-medium">Source</th>
                </tr>
              </thead>
              <tbody>
                {rows.map((feed) => {
                  const pinned = feed.preferred ?? AUTOMATIC;
                  return (
                    <tr key={feed.symbol} className="h-10 border-b border-border" data-testid={`symbol-row-${feed.symbol}`}>
                      <td className="pr-2">
                        <Checkbox aria-label={`Tick ${feed.symbol}`} checked={picked.has(feed.symbol)} onChange={(e) => toggle(feed.symbol, e.target.checked)} data-testid={`symbol-select-${feed.symbol}`} />
                      </td>
                      <th scope="row" className="whitespace-nowrap pr-4 font-medium">{feed.symbol}</th>
                      <td className="pr-4 text-text-2" data-testid={`symbol-active-${feed.symbol}`}>{feed.active ? feedName(rows, feed.active) : 'None yet'}</td>
                      <td className="py-1">
                        <Select size="compact" value={pinned} disabled={busy} aria-label={`Data source for ${feed.symbol}`} className="w-60"
                          onChange={(e) => void apply([feed], e.target.value)} data-testid={`symbol-source-${feed.symbol}`}>
                          <option value={AUTOMATIC}>Automatic</option>
                          {feed.options.map((o) => <option key={o.adapter_id} value={o.adapter_id} disabled={!usable(o)}>{o.name}{whyNot(o)}</option>)}
                          {pinned !== AUTOMATIC && !feed.options.some((o) => o.adapter_id === pinned) && <option value={pinned} disabled>{absentName(pinned, plugins ?? [])}</option>}
                        </Select>
                        {/* A plugin's name can be too long for the closed list: the mark stays. */}
                        {isPluginFeed(pinned) && (
                          <span className="mt-1 flex items-center gap-1 text-xs text-text-2" data-testid={`plugin-mark-${feed.symbol}`}>
                            <Plug size={16} strokeWidth={1.5} aria-hidden="true" />
                            {pluginMark(feed, pinned, plugins ?? [])}
                          </span>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </>
      )}
    </section>
  );
};
