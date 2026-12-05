// What the watchlist's columns read from a quote, and the order they sort into.
import type { QuoteDto } from './types';
import type { WatchColumn } from './watchlists';

export type QuoteColumn = Exclude<WatchColumn, 'source'>;

const positive = (value: number) => (value > 0 ? value : null);
const spread = (q: QuoteDto) => (q.bid > 0 && q.ask >= q.bid ? q.ask - q.bid : null);

/** What a column sorts by; `null` when the quote does not say. */
export const VALUES: Record<QuoteColumn, (q: QuoteDto) => number | null> = {
  last: (q) => positive(q.last),
  change: (q) => q.change_pct,
  bid: (q) => positive(q.bid),
  ask: (q) => positive(q.ask),
  spread,
  volume: (q) => positive(q.volume),
  open: (q) => positive(q.open),
  high: (q) => positive(q.high),
  low: (q) => positive(q.low),
  vwap: (q) => positive(q.vwap),
  updated: (q) => Date.parse(q.updated_at) || null,
};

/** The symbols in the order asked for. Those without a value go last. */
export function sortSymbols(symbols: string[], quotes: Map<string, QuoteDto>, key: string | null, descending: boolean): string[] {
  if (!key) return symbols;
  const direction = descending ? -1 : 1;
  if (key === 'symbol') return [...symbols].sort((a, b) => a.localeCompare(b) * direction);
  const value = (symbol: string) => {
    const quote = quotes.get(symbol);
    return quote ? VALUES[key as QuoteColumn]?.(quote) ?? null : null;
  };
  return [...symbols].sort((a, b) => {
    const [av, bv] = [value(a), value(b)];
    if (av === null || bv === null) return Number(av === null) - Number(bv === null);
    return (av - bv) * direction;
  });
}
