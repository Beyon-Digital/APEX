import type { ColumnDef } from '@tanstack/react-table';
import type { QuoteColumn } from '../../lib/watchlistValues';
import type { WatchColumn } from '../../lib/watchlists';
import { QuoteCell, SourceCell } from './WatchlistCells';

const HEADERS: Record<QuoteColumn, string> = {
  last: 'Last', change: 'Chg%', bid: 'Bid', ask: 'Ask', spread: 'Spread', volume: 'Volume', open: 'Open', high: 'High', low: 'Low', vwap: 'VWAP', updated: 'Updated',
};
const TEST_IDS: Partial<Record<QuoteColumn, string>> = { last: 'watchlist-sort-last', change: 'watchlist-sort-chg' };

/** Depends only on which columns are chosen: see `WatchlistFeeds`. */
export function watchlistColumns(chosen: WatchColumn[]): ColumnDef<string, any>[] {
  return [
    {
      id: 'symbol', header: 'Symbol', accessorFn: (symbol) => symbol, sortDescFirst: false, meta: { headerTestId: 'watchlist-sort-symbol' },
      cell: ({ row }) => row.original,
    },
    ...chosen.map((column): ColumnDef<string, any> => (column === 'source'
      ? {
        id: 'source', header: () => <span title="Data source">Src</span>, enableSorting: false, meta: { tight: true },
        cell: ({ row }) => <SourceCell symbol={row.original} />,
      }
      : {
        id: column, header: HEADERS[column], accessorFn: (symbol) => symbol, sortDescFirst: true,
        meta: { align: 'right', headerTestId: TEST_IDS[column] },
        cell: ({ row }) => <QuoteCell symbol={row.original} column={column} />,
      })),
  ];
}
