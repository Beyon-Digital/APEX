import { useMarketStore } from '../stores/marketStore';
import { setSymbolProvider } from './tauri';

/**
 * Choose the data source of one symbol, or `null` for automatic, and remember it: the app forgets
 * the choice when it restarts. Nothing is remembered when the app refuses.
 */
export async function pinFeed(symbol: string, adapterId: string | null): Promise<void> {
  await setSymbolProvider(symbol, adapterId);
  useMarketStore.getState().setProviderPref(symbol, adapterId);
}
