import React, { useContext, useEffect, useRef, useState } from 'react';
import { formatCount, formatPct, formatPrice, formatTimestamp } from '../../lib/format';
import { VALUES, type QuoteColumn } from '../../lib/watchlistValues';
import type { QuoteDto } from '../../lib/types';
import { FeedPicker } from './FeedPicker';
import { WatchlistFeeds } from './watchlistFeeds';
import { useMarketStore } from '../../stores/marketStore';
import { LastPrice } from './LastPrice';

const dash = <span className="text-text-3">—</span>;

function text(column: QuoteColumn, quote: QuoteDto, symbol: string): React.ReactNode {
  if (column === 'change') {
    const tone = quote.change_pct > 0 ? 'text-success' : quote.change_pct < 0 ? 'text-danger' : 'text-text-3';
    return <span className={tone}>{formatPct(quote.change_pct)}</span>;
  }
  if (column === 'updated') return formatTimestamp(quote.updated_at);
  const value = VALUES[column](quote);
  if (value === null) return dash;
  return column === 'volume' ? formatCount(value, symbol) : formatPrice(value, symbol);
}

/** A price that flashes as it moves. */
const Last: React.FC<{ quote: QuoteDto; symbol: string }> = ({ quote, symbol }) => {
  const previous = useRef(quote.last);
  const [flash, setFlash] = useState('');
  useEffect(() => {
    const before = previous.current;
    previous.current = quote.last;
    if (quote.last === before) return;
    setFlash(quote.last > before ? 'price-flash-up' : 'price-flash-down');
    const timer = setTimeout(() => setFlash(''), 700);
    return () => clearTimeout(timer);
  }, [quote.last]);
  return <span className={flash} data-testid={`watchlist-price-${symbol}`}><LastPrice quote={quote} symbol={symbol} /></span>;
};

/** Each cell watches its own symbol, so a quote redraws only its row. */
export const QuoteCell: React.FC<{ symbol: string; column: QuoteColumn }> = ({ symbol, column }) => {
  const quote = useMarketStore((s) => s.quotes.get(symbol));
  const read = useMarketStore((s) => s.quotesRead);
  if (!quote) {
    if (!read) return <span className="inline-block h-3 w-8 rounded bg-surface-2 align-middle" data-testid="watchlist-quote-loading" aria-label="Loading" role="img" />;
    return column === 'last' ? <span className="text-text-3">No quote</span> : dash;
  }
  return column === 'last' ? <Last quote={quote} symbol={symbol} /> : <>{text(column, quote, symbol)}</>;
};

export const SourceCell: React.FC<{ symbol: string }> = ({ symbol }) => {
  const { feeds, refresh } = useContext(WatchlistFeeds);
  return <FeedPicker symbol={symbol} feed={feeds[symbol]} onChanged={refresh} />;
};
