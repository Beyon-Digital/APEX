import React, { useMemo, useState } from 'react';
import { LogOut } from 'lucide-react';
import { usePositionQuotes } from '../../hooks/usePositionQuotes';
import { useBrokerAccess } from '../../lib/brokerAccess';
import { sessionBlock } from '../../lib/orderRequest';
import { positionKey, refreshPositions } from '../../lib/positions';
import type { PositionDto } from '../../lib/types';
import { useOrderStore } from '../../stores/orderStore';
import { useTicketStore } from '../../stores/ticketStore';
import { DataGrid, type RowAction } from '../app/DataGrid';
import { ClosePositionDialog } from './ClosePositionDialog';
import { positionColumns } from './positionColumns';

export const PositionsPanel: React.FC = () => {
  const positions = useOrderStore((s) => s.positions);
  const read = useOrderStore((s) => s.positionsRead);
  const error = useOrderStore((s) => s.positionsError);
  const access = useBrokerAccess();
  const showTicket = useTicketStore((s) => s.show);
  const [closing, setClosing] = useState<PositionDto | null>(null);

  const rows = useMemo(() => positions.filter((p) => p.quantity !== 0), [positions]);
  const symbols = useMemo(() => [...new Set(rows.map((p) => p.symbol))], [rows]);
  const quotes = usePositionQuotes(symbols);

  const actions = (position: PositionDto): RowAction[] => {
    const broker = access(position.broker_id);
    // A missing session token does not disable the button: the dialog says what to do about it.
    const product = position.product ?? '';
    return [{
      id: 'close',
      label: `Close ${[position.symbol, product].filter(Boolean).join(' ')} position`,
      icon: <LogOut size={16} strokeWidth={1.5} aria-hidden="true" />,
      testId: ['position-close', position.broker_id, position.symbol, product].filter(Boolean).join('-'),
      disabled: Boolean(broker.blocked),
      reason: broker.blocked ?? sessionBlock(broker) ?? undefined,
      onSelect: () => setClosing(position),
    }];
  };

  return (
    <div className="flex h-full min-h-0 flex-col" data-testid="positions-panel">
      <div className="flex shrink-0 items-center justify-between gap-2 border-b border-border px-3 py-2">
        <h2 className="text-sm font-semibold text-text">Positions</h2>
        <span className="text-xs tabular-nums text-text-3">{!read && rows.length === 0 ? (error ? 'Unavailable' : 'Loading') : `${rows.length} open`}</span>
      </div>
      <DataGrid
        label="Positions"
        columns={positionColumns(rows, access, quotes)}
        rows={rows}
        rowKey={positionKey}
        rowTestId="position-row"
        rowAttributes={(position) => ({ 'data-position': positionKey(position) })}
        loading={!read && !error}
        error={error}
        onRetry={() => void refreshPositions()}
        empty={{ message: 'No open positions.', actionLabel: 'Place an order', onAction: showTicket }}
        actions={actions}
        actionSlots={1}
        onActivate={(position) => { if (!access(position.broker_id).blocked) setClosing(position); }}
        initialSorting={[{ id: 'symbol', desc: false }]}
      />
      {closing && (
        <ClosePositionDialog
          key={positionKey(closing)}
          position={closing}
          current={rows.find((p) => positionKey(p) === positionKey(closing))}
          access={access(closing.broker_id)}
          onClose={() => setClosing(null)}
        />
      )}
    </div>
  );
};
