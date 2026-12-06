import React, { useState } from 'react';
import { setSymbolProvider } from '../../lib/tauri';
import type { SymbolFeedDto } from '../../lib/types';
import { useMarketStore } from '../../stores/marketStore';
import { feedShortName, isPluginFeed } from '../../lib/feeds';
import { cn } from '../../lib/cn';
import { useRowTabIndex } from '../app/rowTabIndex';
import { Button } from '../ui/button';
import { DropdownMenu, DropdownMenuContent, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuTrigger } from '../ui/dropdown-menu';

const AUTOMATIC = 'auto';

interface FeedPickerProps {
  symbol: string;
  feed: SymbolFeedDto | undefined;
  onChanged: () => void;
}

/**
 * Source badge for a ticker. Click to see every data feed that could serve it,
 * whether each is connected, and pin one (or go back to automatic).
 */
export const FeedPicker: React.FC<FeedPickerProps> = ({ symbol, feed, onChanged }) => {
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const setPref = useMarketStore((s) => s.setProviderPref);
  const forgetQuotes = useMarketStore((s) => s.forgetQuotes);
  const tabIndex = useRowTabIndex();

  const choose = async (adapterId: string | null) => {
    setError(null);
    try {
      await setSymbolProvider(symbol, adapterId);
      setPref(symbol, adapterId);
      // A plugin's figures do not outlive the choice, and nothing older replaces them on its own.
      if (isPluginFeed(adapterId) || isPluginFeed(feed?.preferred)) forgetQuotes([symbol]);
      setOpen(false);
      onChanged();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  const active = feed?.active ?? null;
  const pinned = feed?.preferred ?? null;
  const activeOption = feed?.options.find((o) => o.adapter_id === active);

  return (
    // Not modal: a modal menu hides the rest of the page from assistive technology while it stays focusable.
    <DropdownMenu modal={false} open={open} onOpenChange={(next) => { setOpen(next); if (!next) setError(null); }}>
      <DropdownMenuTrigger asChild>
        <Button
          variant="ghost"
          tabIndex={tabIndex}
          title={active ? `Data from ${activeOption?.name ?? active}${pinned ? ' (pinned)' : ' (automatic)'}. Click to change.` : 'Choose a data feed'}
          // The visible letters lead the name, so asking for them by voice finds the button.
          aria-label={`${feedShortName(active)}, data source for ${symbol}: ${activeOption?.name ?? 'not known'}${pinned ? ', pinned' : ''}`}
          data-testid={`feed-badge-${symbol}`}
          className={cn('h-5 rounded px-0.5 text-xs font-normal', pinned && 'border border-accent text-accent')}
        >
          {feedShortName(active)}
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-64" data-testid="feed-menu">
        <DropdownMenuLabel>Data for {symbol}</DropdownMenuLabel>
        <DropdownMenuRadioGroup value={pinned ?? AUTOMATIC}>
          {/* The menu stays until the choice has been taken. */}
          <DropdownMenuRadioItem value={AUTOMATIC} onSelect={(e) => { e.preventDefault(); void choose(null); }} data-testid="feed-auto">
            <span className="flex-1">Automatic</span>
            <span className="text-xs text-text-3">best available</span>
          </DropdownMenuRadioItem>
          {(feed?.options ?? []).map((option) => {
            const usable = option.supports && option.ready;
            return (
              <DropdownMenuRadioItem
                key={option.adapter_id}
                value={option.adapter_id}
                disabled={!usable}
                onSelect={(e) => { e.preventDefault(); void choose(option.adapter_id); }}
                data-testid={`feed-option-${option.adapter_id}`}
                // Its reason must stay readable, so a feed that cannot be used is not faded.
                className="data-[disabled]:opacity-100"
              >
                <span className="min-w-0 flex-1">
                  <span className="flex items-baseline justify-between gap-2">
                    <span className={usable ? undefined : 'text-text-3'}>{option.name}</span>
                    <span className="text-xs text-text-3">{option.quality}</span>
                  </span>
                  {!usable && <span className="block text-xs text-text-3">{option.unavailable_reason}</span>}
                  {usable && active === option.adapter_id && <span className="block text-xs text-text-2">Serving this ticker now</span>}
                </span>
              </DropdownMenuRadioItem>
            );
          })}
        </DropdownMenuRadioGroup>
        {error && <p className="px-2 py-1 text-sm text-danger" role="alert">{error}</p>}
        <p className="px-2 py-1 text-xs text-text-3">Add more feeds under Settings &gt; Accounts.</p>
      </DropdownMenuContent>
    </DropdownMenu>
  );
};
