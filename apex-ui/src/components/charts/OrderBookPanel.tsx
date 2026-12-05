import React, { useCallback, useEffect, useRef, useState } from 'react';
import { CircleAlert } from 'lucide-react';
import { getOrderBook } from '../../lib/tauri';
import type { OrderBookDto } from '../../lib/types';
import { useMarketStore } from '../../stores/marketStore';
import { OrderBookHeatmap } from './OrderBookHeatmap';
import { formatPrice } from '../../lib/format';
import { Button } from '../ui/button';
import { Select } from '../ui/select';

const POLL_MS = 2_000;

interface Read {
  /** The last book read, which may be for a symbol no longer chosen. */
  book: OrderBookDto | null;
  error: string | null;
  /** Which symbol the error is about. */
  failed: string | null;
}

export const OrderBookPanel: React.FC<{ defaultSymbol?: string }> = ({ defaultSymbol }) => {
  const watchlist = useMarketStore((s) => s.watchlist);
  const [symbol, setSymbol] = useState(defaultSymbol ?? watchlist[0] ?? 'RELIANCE.NS');
  const [read, setRead] = useState<Read>({ book: null, error: null, failed: null });
  // A slow answer for a symbol since left, or an older read, must not replace a newer one.
  const asked = useRef(0);

  useEffect(() => {
    if (defaultSymbol) setSymbol(defaultSymbol);
  }, [defaultSymbol]);

  const refresh = useCallback(async () => {
    const mine = ++asked.current;
    try {
      const book = await getOrderBook(symbol);
      if (mine === asked.current) setRead({ book, error: null, failed: null });
    } catch (err) {
      const error = err instanceof Error ? err.message : String(err);
      if (mine === asked.current) setRead((previous) => ({ book: previous.book, error, failed: symbol }));
    }
  }, [symbol]);

  useEffect(() => {
    void refresh();
    const id = setInterval(() => void refresh(), POLL_MS);
    return () => clearInterval(id);
  }, [refresh]);

  // Another symbol's depth is never shown under this one's name.
  const book = read.book?.symbol === symbol ? read.book : null;
  const error = read.failed === symbol ? read.error : null;
  // Only a source known to be real is shown as real.
  const real = book?.source === 'binance';
  const hasQuote = useMarketStore((s) => s.quotes.has(symbol));
  const quotesRead = useMarketStore((s) => s.quotesRead);
  const empty = book !== null && book.bids.length === 0 && book.asks.length === 0;
  const spread = book && book.bids.length > 0 && book.asks.length > 0 ? book.asks[0].price - book.bids[0].price : null;

  return (
    <div className="flex h-full flex-col" data-testid="order-book-panel">
      <div className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1 border-b border-border px-3 py-2">
        <h2 className="text-sm font-semibold text-text">Order book</h2>
        <Select size="compact" className="w-40" value={symbol} onChange={(e) => setSymbol(e.target.value)} aria-label="Order book symbol" data-testid="book-symbol-select">
          {watchlist.map((s) => <option key={s} value={s}>{s}</option>)}
          {!watchlist.includes(symbol) && <option value={symbol}>{symbol}</option>}
        </Select>
        {book && !empty && (
          <span className="ml-auto flex flex-wrap items-center gap-x-3 text-xs tabular-nums text-text-2">
            <span className={real ? undefined : 'rounded border border-border-strong px-1 font-semibold text-text'} data-testid="book-source">{real ? 'Real depth from Binance' : 'Estimated'}</span>
            {spread !== null && <span>{real ? 'Spread' : 'Estimated spread'} {formatPrice(spread, symbol)}</span>}
          </span>
        )}
      </div>
      {book && !empty && !real && (
        <div role="note" className="flex shrink-0 items-start gap-2 border-b border-border bg-surface-2 px-3 py-2 text-xs text-text" data-testid="book-estimated">
          <CircleAlert size={16} strokeWidth={1.5} className="shrink-0" aria-hidden="true" />
          <p className="min-w-0">
            <strong className="font-semibold">Estimated depth, not a real order book.</strong>{' '}
            APEX made up these levels around the last quote: do not read size or liquidity from them.
            {/* Only a watched symbol's quote is read here, so only then is its absence known. */}
            {quotesRead && !hasQuote && watchlist.includes(symbol) && ` APEX has no quote for ${symbol}, so even the prices may be placeholders.`}
          </p>
        </div>
      )}
      {book && error && (
        <div role="alert" className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-1 text-xs text-text">
          <CircleAlert size={16} strokeWidth={1.5} className="shrink-0 text-danger" aria-hidden="true" />
          <span className="min-w-0 flex-1 break-words">This book is out of date: {error}</span>
          <Button size="compact" onClick={() => void refresh()}>Try again</Button>
        </div>
      )}
      <div className="min-h-0 flex-1">
        {book && !empty ? (
          <OrderBookHeatmap bids={book.bids} asks={book.asks} symbol={book.symbol} estimated={!real} />
        ) : empty ? (
          <div className="flex h-full flex-col items-center justify-center gap-2 p-3 text-center">
            <p className="text-sm text-text-2">No depth for {symbol}.</p>
            <Button size="compact" onClick={() => void refresh()}>Try again</Button>
          </div>
        ) : error ? (
          <div className="flex h-full flex-col items-center justify-center gap-2 p-3 text-center">
            <p role="alert" className="max-w-reading break-words text-sm text-danger">Could not read the order book for {symbol}: {error}</p>
            <Button size="compact" onClick={() => void refresh()}>Try again</Button>
          </div>
        ) : (
          <div className="flex h-full flex-col justify-center gap-2 p-3" role="status" aria-label="Loading depth" data-testid="book-loading">
            {[0, 1, 2, 3, 4].map((i) => <span key={i} className="block h-4 rounded bg-surface-2" />)}
          </div>
        )}
      </div>
    </div>
  );
};
