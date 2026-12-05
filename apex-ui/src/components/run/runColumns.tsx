import type { ColumnDef } from '@tanstack/react-table';
import { currencyOf, formatPnl, formatQuantity } from '../../lib/format';
import { fitWidth } from '../../lib/gridWidth';
import { positionText, type RunRow } from '../../lib/runs';
import { ModeBadge, StateText } from './RunBadges';

const pnlText = (row: RunRow) => (row.position.pnl === null ? '—' : `${formatPnl(row.position.pnl)} ${currencyOf(row.symbol)}`.trim());
const pnlTone = (value: number | null) => (value === null || value === 0 ? 'text-text-3' : value > 0 ? 'text-success' : 'text-danger');
const heldTone = (row: RunRow) => (row.position.state === 'long' ? 'text-success' : row.position.state === 'short' ? 'text-danger' : 'text-text-3');
const position = (row: RunRow) => positionText(row, formatQuantity);
const trades = (row: RunRow) => `${row.kind} ${row.symbol}`;

/** Room for an icon and the words beside it. */
const ICON_PX = 20;

/** The Run grid: the mode and name stay in view, then what is read most, so a narrow tile shows that. */
export function runColumns(rows: RunRow[]): ColumnDef<RunRow, any>[] {
  return [
    {
      id: 'run', header: 'Run', size: Math.min(240, fitWidth(rows.map((r) => r.name), 112) + 48), accessorFn: (r) => `${r.live ? 0 : 1} ${r.name}`,
      cell: ({ row: { original: r } }) => (
        <span className="flex items-center gap-2" title={r.name}>
          <ModeBadge live={r.live} />
          <span className="truncate font-medium">{r.name}</span>
        </span>
      ),
    },
    {
      id: 'state', header: 'State', size: Math.min(220, fitWidth(rows.map((r) => r.state.label), 96) + ICON_PX), accessorFn: (r) => r.state.label,
      cell: ({ row: { original: r } }) => <StateText state={r.state} testId="run-state" />,
    },
    {
      id: 'position', header: 'Position', size: fitWidth(rows.map(position), 80), accessorFn: position,
      cell: ({ row: { original: r } }) => <span className={heldTone(r)} data-testid="run-position">{position(r)}</span>,
    },
    {
      id: 'pnl', header: 'P&L', size: fitWidth(rows.map(pnlText), 72), meta: { align: 'right' }, accessorFn: (r) => r.position.pnl ?? 0,
      cell: ({ row: { original: r } }) => <span className={pnlTone(r.position.pnl)} data-testid="run-pnl">{pnlText(r)}</span>,
    },
    {
      id: 'trades', header: 'What it is', size: fitWidth(rows.map(trades), 112), accessorFn: trades,
      cell: ({ row: { original: r } }) => <><span className="text-text-2">{r.kind}</span> {r.symbol}</>,
    },
    {
      id: 'broker', header: 'Broker', size: 104, meta: { grow: true }, accessorFn: (r) => r.brokerName,
      cell: ({ row: { original: r } }) => <span data-testid="run-broker">{r.brokerName}</span>,
    },
  ];
}
