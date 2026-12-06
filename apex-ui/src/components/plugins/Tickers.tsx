import React, { useState } from 'react';
import { setSymbolProvider } from '../../lib/tauri';
import type { PluginViewDto } from '../../lib/types';
import { useMarketStore } from '../../stores/marketStore';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { asSymbol } from './words';

/** The tickers the user chose this plugin for. It prices these and no others. */
export const Tickers: React.FC<{ plugin: PluginViewDto; pinned: string[]; onChanged: () => Promise<void> }> = ({ plugin, pinned, onChanged }) => {
  const [typed, setTyped] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const choose = async (symbol: string, feed: string | null) => {
    setBusy(true);
    setError(null);
    try {
      await setSymbolProvider(symbol, feed);
      const market = useMarketStore.getState();
      if (feed && !market.watchlist.includes(symbol)) market.addToWatchlist(symbol);
      market.setProviderPref(symbol, feed);
      market.forgetQuotes([symbol]);
      setTyped('');
      await onChanged();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const add = (event: React.FormEvent) => {
    event.preventDefault();
    const symbol = asSymbol(typed);
    if (!symbol) {
      setError('Enter a ticker of up to 20 characters.');
      return;
    }
    void choose(symbol, plugin.feed_id);
  };

  return (
    <section className="flex flex-col gap-2" data-testid="plugin-tickers">
      <h5 className="text-sm font-semibold text-text">Tickers it prices</h5>
      {pinned.length > 0 && (
        <ul className="divide-y divide-border">
          {pinned.map((symbol) => {
            const unknown = plugin.rejected.find((r) => r.symbol === symbol);
            return (
              <li key={symbol} className="flex flex-wrap items-center justify-between gap-x-3 py-1 text-sm">
                <span className="min-w-0 break-words text-text">
                  {symbol}
                  {unknown && <span className="ml-2 text-text-2">The plugin does not serve it: {unknown.reason}</span>}
                </span>
                <Button size="compact" variant="ghost" disabled={busy} onClick={() => void choose(symbol, null)} aria-label={`Return ${symbol} to automatic`}>Return to automatic</Button>
              </li>
            );
          })}
        </ul>
      )}
      {plugin.enabled ? (
        <form onSubmit={add} className="flex flex-wrap items-end gap-2">
          <label className="flex min-w-0 flex-1 basis-40 flex-col gap-1 text-sm font-medium text-text">
            Ticker
            <Input size="compact" value={typed} onChange={(e) => { setTyped(e.target.value); setError(null); }} aria-invalid={Boolean(error) || undefined} data-testid="plugin-ticker-input" />
          </label>
          <Button type="submit" size="compact" disabled={busy || !typed.trim()} data-testid="plugin-ticker-add">Price with this plugin</Button>
        </form>
      ) : <p className="text-sm text-text-2">Enable the plugin to choose tickers for it.</p>}
      {error && <p role="alert" className="break-words text-sm text-danger">{error}</p>}
      <p className="text-xs text-text-3">Its prices fill paper orders and fire alerts on these tickers. They never value a live order.</p>
    </section>
  );
};
