import React, { useMemo, useState } from 'react';
import { CircleAlert, History, Pencil, X } from 'lucide-react';
import { HISTORY_LIMIT, useOrderHistory } from '../../hooks/useOrderHistory';
import { useBrokerAccess } from '../../lib/brokerAccess';
import { formatQuantity } from '../../lib/format';
import { filterOrders, isUnknownOutcome, isWorking, NO_FILTERS, orderKey, sideLabel } from '../../lib/orders';
import { cancelOrder } from '../../lib/tauri';
import type { OrderDto } from '../../lib/types';
import { useBlotterStore } from '../../stores/blotterStore';
import { useBrokerStore } from '../../stores/brokerStore';
import { useTicketStore } from '../../stores/ticketStore';
import { DataGrid, type RowAction } from '../app/DataGrid';
import { OrderAuditDrawer } from '../audit/OrderTimeline';
import { Button } from '../ui/button';
import { BlotterToolbar } from './BlotterToolbar';
import { CancelAllDialog } from './CancelAllDialog';
import { ModifyOrderDialog } from './ModifyOrderDialog';
import { orderColumns } from './orderColumns';

const icon = (Icon: typeof X) => <Icon size={16} strokeWidth={1.5} aria-hidden="true" />;

export const OrderBlotter: React.FC = () => {
  const { orders, loading, error, truncated, refresh } = useOrderHistory();
  const { filters, clearFilters } = useBlotterStore();
  const access = useBrokerAccess();
  const connections = useBrokerStore((s) => s.connections);
  const showTicket = useTicketStore((s) => s.show);
  const [auditing, setAuditing] = useState<OrderDto | null>(null);
  const [modifying, setModifying] = useState<string | null>(null);
  const [cancellingAll, setCancellingAll] = useState<string[] | null>(null);
  const [cancelling, setCancelling] = useState<ReadonlySet<string>>(new Set());
  const [cancelError, setCancelError] = useState<{ key: string; message: string } | null>(null);

  const shown = useMemo(() => filterOrders(orders, filters), [orders, filters]);
  const filtering = (Object.keys(NO_FILTERS) as (keyof typeof NO_FILTERS)[]).some((key) => filters[key] !== NO_FILTERS[key]);
  const working = shown.filter(isWorking);
  const columns = orderColumns(shown, access);
  const brokers = [...new Set([...orders.map((o) => o.broker_id), ...(filters.broker === 'all' ? [] : [filters.broker]), ...connections.filter((c) => c.execution_available || c.mode === 'paper').map((c) => c.broker_id)])]
    .map((id) => ({ id, name: access(id).name }));

  const cancel = async (order: OrderDto) => {
    const key = orderKey(order);
    setCancelling((current) => new Set(current).add(key));
    setCancelError(null);
    try {
      await cancelOrder(order.id, order.broker_id);
      await refresh();
    } catch (err) {
      setCancelError({ key, message: err instanceof Error ? err.message : String(err) });
    } finally {
      setCancelling((current) => { const next = new Set(current); next.delete(key); return next; });
    }
  };

  const actions = (order: OrderDto): RowAction[] => {
    const key = orderKey(order);
    const broker = access(order.broker_id);
    const what = `${sideLabel(order.side)} ${order.symbol}`;
    const list: RowAction[] = [{ id: 'audit', label: `Audit trail of ${what}`, icon: icon(History), testId: `blotter-audit-${order.id}`, onSelect: () => setAuditing(order) }];
    if (!isWorking(order)) return list;
    // The simulator changes only orders that are waiting; an unconfirmed placement has no broker id.
    if (!isUnknownOutcome(order) && !(order.status === 'PartiallyFilled' && !broker.live)) {
      list.push({ id: 'modify', label: `Modify ${what}`, icon: icon(Pencil), testId: `blotter-modify-${order.id}`, onSelect: () => setModifying(key), disabled: Boolean(broker.blocked), reason: broker.blocked ?? undefined });
    }
    // Cancelling is always offered: it only reduces what can happen.
    list.push({ id: 'cancel', label: `Cancel ${what}`, icon: icon(X), testId: `blotter-cancel-${order.id}`, destructive: true, disabled: cancelling.has(key), onSelect: () => void cancel(order) });
    return list;
  };

  const modified = orders.find((o) => orderKey(o) === modifying);
  const failedOrder = cancelError ? orders.find((o) => orderKey(o) === cancelError.key) : undefined;
  const count = filtering ? `${shown.length} of ${orders.length} orders` : `${orders.length} order${orders.length === 1 ? '' : 's'}`;

  return (
    <div className="flex h-full min-h-0 flex-col" data-testid="order-blotter">
      <BlotterToolbar
        brokers={brokers}
        count={loading ? 'Loading' : count}
        cancelAllLabel={`Cancel ${filtering ? 'shown' : 'all'} (${working.length})`}
        canCancelAll={working.length > 0}
        onCancelAll={() => setCancellingAll(working.map(orderKey))}
        onRefresh={() => void refresh()}
      />
      {truncated && <p className="shrink-0 border-b border-border px-3 py-1 text-xs text-text-3">Showing the latest {formatQuantity(HISTORY_LIMIT)} orders. Older ones are not loaded, and filters do not reach them.</p>}
      {cancelError && failedOrder && isWorking(failedOrder) && (
        <div role="alert" className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-1 text-xs text-text" data-testid="blotter-action-error">
          <CircleAlert size={16} strokeWidth={1.5} className="shrink-0 text-danger" aria-hidden="true" />
          <span className="min-w-0 flex-1 break-words">Could not cancel {sideLabel(failedOrder.side)} {failedOrder.symbol}: {cancelError.message}</span>
          <Button size="compact" onClick={() => void cancel(failedOrder)}>Try again</Button>
          <Button size="compact" variant="ghost" onClick={() => setCancelError(null)}>Dismiss</Button>
        </div>
      )}
      <DataGrid
        label="Orders"
        columns={columns}
        rows={shown}
        rowKey={orderKey}
        rowTestId="blotter-row"
        rowAttributes={(order) => ({ 'data-order-id': order.id })}
        loading={loading}
        error={error}
        onRetry={() => void refresh()}
        empty={orders.length > 0
          ? { message: 'No orders match these filters.', actionLabel: 'Clear filters', onAction: clearFilters }
          : { message: 'No orders yet.', actionLabel: 'Place an order', onAction: showTicket }}
        actions={actions}
        actionSlots={3}
        onActivate={setAuditing}
        detail={(order) => order.rejection_reason ? (
          <>
            {isUnknownOutcome(order) && <p className="text-danger">The broker did not confirm this order. Check with the broker before sending it again.</p>}
            <p className="break-words" data-testid="blotter-rejection-reason">{order.rejection_reason}</p>
          </>
        ) : null}
        initialSorting={[{ id: 'created', desc: true }]}
      />
      {auditing && <OrderAuditDrawer orderId={auditing.id} brokerId={auditing.broker_id} onClose={() => setAuditing(null)} />}
      {modified && <ModifyOrderDialog key={modifying} order={modified} access={access(modified.broker_id)} onClose={() => setModifying(null)} onModified={() => void refresh()} />}
      {cancellingAll && <CancelAllDialog keys={cancellingAll} orders={orders} access={access} onClose={() => setCancellingAll(null)} onDone={() => void refresh()} />}
    </div>
  );
};
