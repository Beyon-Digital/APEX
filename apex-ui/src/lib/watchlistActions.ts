import { getQuote, subscribeSymbols, unsubscribeSymbols } from './tauri';
import { activeList, useMarketStore } from '../stores/marketStore';

export interface WatchlistResult {
  ok: boolean;
  message: string;
}

const QUOTE_ATTEMPTS = 4;
const QUOTE_RETRY_MS = 700;

/**
 * Add a symbol to the watchlist shown. A symbol chosen from search results is known
 * to exist; a hand-typed one must produce a quote first so typos don't turn
 * into rows that never update.
 */
export async function addSymbolToWatchlist(rawSymbol: string, known: boolean): Promise<WatchlistResult> {
  const symbol = rawSymbol.trim().toUpperCase();
  if (!symbol) return { ok: false, message: 'Enter a symbol.' };
  const store = useMarketStore.getState();
  const list = activeList(store);
  if (list.symbols.includes(symbol)) {
    return { ok: false, message: `${symbol} is already in the list ${list.name}.` };
  }
  if (known) {
    store.addToWatchlist(symbol);
    return { ok: true, message: `Added ${symbol}.` };
  }
  try {
    await subscribeSymbols([symbol]);
    for (let attempt = 0; attempt < QUOTE_ATTEMPTS; attempt += 1) {
      try {
        const quote = await getQuote(symbol);
        if (quote && quote.symbol) {
          useMarketStore.getState().addToWatchlist(symbol, list.id);
          return { ok: true, message: `Added ${symbol}.` };
        }
      } catch {
        // Not streaming yet; retry briefly.
      }
      await new Promise((resolve) => setTimeout(resolve, QUOTE_RETRY_MS));
    }
  } catch {
    // fall through to the not-found message
  }
  // It never produced a quote, so stop the feed from polling a non-existent ticker.
  if (!useMarketStore.getState().watchlist.includes(symbol)) void unsubscribeSymbols([symbol]).catch(() => undefined);
  return {
    ok: false,
    message: `Couldn't find a live quote for ${symbol}. Pick a result from the list or check the ticker.`,
  };
}

export function removeSymbolFromWatchlist(rawSymbol: string): WatchlistResult {
  const symbol = rawSymbol.trim().toUpperCase();
  const store = useMarketStore.getState();
  const list = activeList(store);
  if (!list.symbols.includes(symbol)) {
    return { ok: false, message: `${symbol} is not in the list ${list.name}.` };
  }
  store.removeFromWatchlist(symbol);
  return { ok: true, message: `Removed ${symbol}.` };
}
