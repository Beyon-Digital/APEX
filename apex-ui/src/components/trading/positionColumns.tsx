import type { ColumnDef } from '@tanstack/react-table';
import { LastPrice } from './LastPrice';
import type { BrokerAccess } from '../../lib/brokerAccess';
import { currencyOf, formatPct, formatPnl, formatPrice, formatQuantity } from '../../lib/format';
import { fitWidth } from '../../lib/gridWidth';
import { sideLabel } from '../../lib/orders';
import { quoteAge } from '../../lib/quoteAge';
import type { PositionDto, QuoteDto } from '../../lib/types';

const isShort = (position: PositionDto) => sideLabel(position.side) === 'Sell';
const pnlTone = (value: number) => (value > 0 ? 'text-success' : value < 0 ? 'text-danger' : 'text-text-3');
const signed = (position: PositionDto) => (isShort(position) ? -1 : 1) * Math.abs(position.quantity);

const worth = (position: PositionDto, quote: QuoteDto | undefined) => (quote && quote.last > 0 ? Math.abs(position.quantity) * quote.last : null);
const worthText = (position: PositionDto, quote: QuoteDto | undefined) => {
  const value = worth(position, quote);
  return value === null ? '—' : `${formatPrice(value, position.symbol)} ${currencyOf(position.symbol)}`.trim();
};

/** Room for the price and, when it is old, the clock and its age. */
function lastText(quote: QuoteDto | undefined, symbol: string): string {
  if (!quote || !(quote.last > 0)) return '—';
  const age = quoteAge(quote.updated_at);
  return `${age.stale ? `${age.label}    ` : ''}${formatPrice(quote.last, symbol)}`;
}

/** Positions' columns, the ones read most first: a narrow panel shows those without scrolling. */
export function positionColumns(rows: PositionDto[], access: (brokerId: string) => BrokerAccess, quotes: Map<string, QuoteDto>): ColumnDef<PositionDto, any>[] {
  return [
    {
      id: 'symbol', header: 'Symbol', size: fitWidth(rows.map((p) => (p.product ? `${p.symbol} ${p.product}` : p.symbol)), 96),
      accessorFn: (p) => (p.product ? `${p.symbol} ${p.product}` : p.symbol),
      cell: ({ row: { original: p } }) => (
        <>
          <span className="font-medium">{p.symbol}</span>
          {p.product && <> <span className="text-text-2" data-testid="position-product">{p.product}</span></>}
        </>
      ),
    },
    {
      id: 'quantity', header: 'Qty', size: fitWidth(rows.map((p) => formatQuantity(signed(p))), 56), meta: { align: 'right' }, accessorFn: signed,
      cell: (c) => formatQuantity(signed(c.row.original)),
    },
    {
      id: 'pnl', header: 'P&L', size: fitWidth(rows.map((p) => formatPnl(p.pnl)), 80), meta: { align: 'right' }, accessorFn: (p) => p.pnl,
      cell: (c) => <span className={pnlTone(c.row.original.pnl)}>{formatPnl(c.row.original.pnl)}</span>,
    },
    {
      id: 'side', header: 'Side', size: 56, accessorFn: (p) => (isShort(p) ? 'Short' : 'Long'),
      cell: ({ row: { original: p } }) => <span className={isShort(p) ? 'text-danger' : 'text-success'}>{isShort(p) ? 'Short' : 'Long'}</span>,
    },
    {
      id: 'last', header: 'Last', size: fitWidth(rows.map((p) => lastText(quotes.get(p.symbol), p.symbol)), 80), meta: { align: 'right' },
      accessorFn: (p) => quotes.get(p.symbol)?.last ?? 0,
      cell: (c) => <span data-testid="position-last"><LastPrice quote={quotes.get(c.row.original.symbol)} symbol={c.row.original.symbol} /></span>,
    },
    {
      id: 'value', header: 'Value', size: fitWidth(rows.map((p) => worthText(p, quotes.get(p.symbol))), 96), meta: { align: 'right' },
      accessorFn: (p) => worth(p, quotes.get(p.symbol)) ?? 0,
      cell: (c) => <span data-testid="position-value">{worthText(c.row.original, quotes.get(c.row.original.symbol))}</span>,
    },
    {
      id: 'average', header: 'Avg price', size: fitWidth(rows.map((p) => formatPrice(p.avg_price, p.symbol)), 88), meta: { align: 'right' }, accessorFn: (p) => p.avg_price,
      cell: (c) => formatPrice(c.row.original.avg_price, c.row.original.symbol),
    },
    { id: 'pct', header: 'P&L %', size: fitWidth(rows.map((p) => formatPct(p.pnl_pct)), 72), meta: { align: 'right' }, accessorFn: (p) => p.pnl_pct, cell: (c) => formatPct(c.row.original.pnl_pct) },
    {
      id: 'broker', header: 'Broker', size: 112, meta: { grow: true }, accessorFn: (p) => access(p.broker_id).name,
      cell: (c) => <span data-testid="position-broker">{access(c.row.original.broker_id).name}</span>,
    },
  ];
}
