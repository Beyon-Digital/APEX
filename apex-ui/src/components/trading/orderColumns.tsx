import type { ColumnDef } from '@tanstack/react-table';
import type { BrokerAccess } from '../../lib/brokerAccess';
import { formatPrice, formatQuantity, formatTimestamp, timeZoneLabel } from '../../lib/format';
import { fitWidth } from '../../lib/gridWidth';
import { orderTypeLabel, sideLabel, statusLabel } from '../../lib/orders';
import type { OrderDto } from '../../lib/types';

const price = (value: number | null, symbol: string) => (value == null ? '—' : formatPrice(value, symbol));
const STATUS_TONE: Record<string, string> = { Filled: 'text-success', Rejected: 'text-danger', Cancelled: 'text-text-3' };

/** The blotter's columns, the ones read most first: a narrow tile shows those without scrolling. */
export function orderColumns(rows: OrderDto[], access: (brokerId: string) => BrokerAccess): ColumnDef<OrderDto, any>[] {
  const fit = (text: (o: OrderDto) => string, least: number) => fitWidth(rows.map(text), least);
  return [
    { id: 'symbol', header: 'Symbol', size: 112, accessorFn: (o) => o.symbol, cell: (c) => <span className="font-medium">{c.row.original.symbol}</span> },
    {
      id: 'side', header: 'Side', size: 56, accessorFn: (o) => sideLabel(o.side),
      cell: (c) => <span className={sideLabel(c.row.original.side) === 'Buy' ? 'text-success' : 'text-danger'}>{sideLabel(c.row.original.side)}</span>,
    },
    { id: 'quantity', header: 'Qty', size: fit((o) => formatQuantity(o.quantity), 64), meta: { align: 'right' }, accessorFn: (o) => o.quantity, cell: (c) => formatQuantity(c.row.original.quantity) },
    {
      id: 'status', header: 'Status', size: 88, accessorFn: (o) => statusLabel(o.status),
      cell: (c) => <span className={STATUS_TONE[c.row.original.status]}>{statusLabel(c.row.original.status)}</span>,
    },
    {
      id: 'created', header: `Placed (${timeZoneLabel()})`, size: 184, accessorFn: (o) => Date.parse(o.created_at),
      cell: (c) => <span title={c.row.original.created_at} data-testid="blotter-time">{formatTimestamp(c.row.original.created_at)}</span>,
    },
    { id: 'type', header: 'Type', size: 88, accessorFn: (o) => orderTypeLabel(o.order_type), cell: (c) => orderTypeLabel(c.row.original.order_type) },
    { id: 'limit', header: 'Limit', size: fit((o) => price(o.price, o.symbol), 80), meta: { align: 'right' }, accessorFn: (o) => o.price ?? 0, cell: (c) => price(c.row.original.price, c.row.original.symbol) },
    { id: 'stop', header: 'Stop trigger', size: fit((o) => price(o.stop_price, o.symbol), 104), meta: { align: 'right' }, accessorFn: (o) => o.stop_price ?? 0, cell: (c) => price(c.row.original.stop_price, c.row.original.symbol) },
    { id: 'filled', header: 'Filled', size: fit((o) => formatQuantity(o.filled_qty), 72), meta: { align: 'right' }, accessorFn: (o) => o.filled_qty, cell: (c) => formatQuantity(c.row.original.filled_qty) },
    {
      id: 'average', header: 'Avg fill', size: fit((o) => formatPrice(o.avg_price, o.symbol), 80), meta: { align: 'right' }, accessorFn: (o) => o.avg_price,
      cell: ({ row: { original: o } }) => (o.filled_qty > 0 && o.avg_price > 0 ? formatPrice(o.avg_price, o.symbol) : '—'),
    },
    { id: 'broker', header: 'Broker', size: 112, meta: { grow: true }, accessorFn: (o) => access(o.broker_id).name, cell: (c) => access(c.row.original.broker_id).name },
  ];
}
