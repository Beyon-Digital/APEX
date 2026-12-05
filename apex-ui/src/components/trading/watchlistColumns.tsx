import type { ColumnDef } from '@tanstack/react-table';
import type { SymbolFeedDto } from '../../lib/types';
import type { QuoteColumn } from '../../lib/watchlistValues';
import type { WatchColumn } from '../../lib/watchlists';
import { FeedPicker } from './FeedPicker';
import { QuoteCell } from './WatchlistCells';

const HEADERS: Record<QuoteColumn, string> = {
  last: 'Last', change: 'Chg%', bid: 'Bid', ask: 'Ask', spread: 'Spread', volume: 'Volume', open: 'Open', high: 'High', low: 'Low', vwap: 'VWAP', updated: 'Updated',
};
const TEST_IDS: Partial<Record<QuoteColumn, string>> = { last: 'watchlist-sort-last', change: 'watchlist-sort-chg' };

export function watchlistColumns(chosen: WatchColumn[], feeds: Record<string, SymbolFeedDto>, onFeedChanged: () => void): ColumnDef<string, any>[] {
  return [
    {
      id: 'symbol', header: 'Symbol', accessorFn: (symbol) => symbol, sortDescFirst: false, meta: { headerTestId: 'watchlist-sort-symbol' },
      cell: ({ row }) => row.original,
    },
    ...chosen.map((column): ColumnDef<string, any> => (column === 'source'
      ? {
        id: 'source', header: () => <span title="Data source">Src</span>, enableSorting: false, meta: { tight: true },
        cell: ({ row }) => <FeedPicker symbol={row.original} feed={feeds[row.original]} onChanged={onFeedChanged} />,
      }
      : {
        id: column, header: HEADERS[column], accessorFn: (symbol) => symbol, sortDescFirst: true,
        meta: { align: 'right', headerTestId: TEST_IDS[column] },
        cell: ({ row }) => <QuoteCell symbol={row.original} column={column} />,
      })),
  ];
}
