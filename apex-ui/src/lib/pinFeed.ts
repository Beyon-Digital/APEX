import { useMarketStore } from '../stores/marketStore';
import { isPluginFeed } from './feeds';
import { setSymbolProvider } from './tauri';

/**
 * Choose the data source of one symbol, or `null` for automatic, and remember it: the app forgets
 * the choice when it restarts. Nothing is remembered when the app refuses. `was` is the choice the
 * app reported, where the caller knows it.
 */
export async function pinFeed(symbol: string, adapterId: string | null, was?: string | null): Promise<void> {
  const before = was ?? useMarketStore.getState().providerPrefs[symbol];
  await setSymbolProvider(symbol, adapterId);
  const market = useMarketStore.getState();
  market.setProviderPref(symbol, adapterId);
  // A plugin's figures do not outlive the choice, and nothing older replaces them on its own.
  if (isPluginFeed(adapterId) || isPluginFeed(before)) market.forgetQuotes([symbol]);
}
