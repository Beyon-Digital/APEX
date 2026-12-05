import { useMarketStore } from '../stores/marketStore';
import { getQuote } from './tauri';

/** Read quotes into the store, and say why when none could be read. */
export async function refreshQuotes(symbols: string[]): Promise<void> {
  const results = await Promise.allSettled(symbols.map((symbol) => getQuote(symbol)));
  const store = useMarketStore.getState();
  store.updateQuotes(results.flatMap((r) => (r.status === 'fulfilled' && r.value?.symbol ? [r.value] : [])));
  const failed = results.find((r): r is PromiseRejectedResult => r.status === 'rejected');
  // One symbol without a quote is that row's business; all of them failing is the feed's.
  const all = symbols.length > 0 && results.every((r) => r.status === 'rejected');
  store.noteQuoteRead(all && failed ? String(failed.reason instanceof Error ? failed.reason.message : failed.reason) : null);
}
