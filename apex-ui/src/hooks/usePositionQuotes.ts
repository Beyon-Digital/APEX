import { useEffect, useRef } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { getQuote, subscribeSymbols } from '../lib/tauri';
import type { QuoteDto } from '../lib/types';
import { useMarketStore } from '../stores/marketStore';

const IS_TAURI = typeof window !== 'undefined' && '__TAURI__' in window;
/** The desktop app pushes changes; the browser build only has these reads. */
const READ_MS = IS_TAURI ? 30_000 : 3_000;

/** The latest quote of each held symbol. Symbols that are not watched are subscribed and read here. */
export function usePositionQuotes(symbols: string[]): Map<string, QuoteDto> {
  const watchlist = useMarketStore((s) => s.watchlist);
  const unwatched = [...new Set(symbols)].filter((symbol) => !watchlist.includes(symbol)).sort().join('\n');
  const subscribed = useRef(new Set<string>());

  useEffect(() => {
    const wanted = unwatched ? unwatched.split('\n') : [];
    const added = wanted.filter((symbol) => !subscribed.current.has(symbol));
    subscribed.current = new Set(wanted);
    if (added.length > 0) {
      subscribeSymbols(added).catch((err) => {
        added.forEach((symbol) => subscribed.current.delete(symbol));
        console.warn('[Positions] subscribe failed:', err);
      });
    }
    if (wanted.length === 0) return;
    const read = async () => {
      const results = await Promise.allSettled(wanted.map((symbol) => getQuote(symbol)));
      useMarketStore.getState().updateQuotes(results.flatMap((r) => (r.status === 'fulfilled' && r.value?.symbol ? [r.value] : [])));
    };
    void read();
    const timer = setInterval(() => void read(), READ_MS);
    return () => clearInterval(timer);
  }, [unwatched]);

  const quotes = useMarketStore(useShallow((s) => symbols.map((symbol) => s.quotes.get(symbol))));
  return new Map(quotes.flatMap((quote) => (quote ? [[quote.symbol, quote] as const] : [])));
}
