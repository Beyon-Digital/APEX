import React, { useEffect } from 'react';
import { Plug } from 'lucide-react';
import { cn } from '../../lib/cn';
import { isPluginFeed } from '../../lib/feeds';
import { useMarketStore } from '../../stores/marketStore';
import { usePluginStore } from './pluginStore';
import { pluginLabel } from './words';

/**
 * Said wherever a ticker's figures are acted on or drawn: that a plugin was chosen to supply
 * them. Nothing is shown for any other ticker. With a `timeframe` it speaks for the history too.
 */
export const PluginSourceNote: React.FC<{ symbol: string; timeframe?: string; className?: string }> = ({ symbol, timeframe, className }) => {
  const pinned = useMarketStore((s) => s.providerPrefs[symbol]);
  const feed = isPluginFeed(pinned) ? pinned : null;
  const list = usePluginStore((s) => s.list);
  const load = usePluginStore((s) => s.load);
  useEffect(() => { if (feed) void load(); }, [feed, load]);

  if (!feed || !list) return null;
  const plugin = list.plugins.find((p) => p.feed_id === feed && p.enabled);
  const name = plugin ? pluginLabel(plugin.name) : null;
  const words = !plugin
    ? `${symbol} is set to a plugin that is not enabled, so another source prices it.`
    : timeframe === undefined
      ? `Price from ${name}. It never values a live order.`
      : plugin.timeframes.includes(timeframe)
        ? `History and price from ${name}.`
        : `Price from ${name}. History is built in.`;

  return (
    <p className={cn('flex shrink-0 items-start gap-2 text-xs text-text-2', className)} data-testid="plugin-source-note">
      <Plug size={16} strokeWidth={1.5} className="shrink-0" aria-hidden="true" />
      <span className="min-w-0 break-words">{words}</span>
    </p>
  );
};
