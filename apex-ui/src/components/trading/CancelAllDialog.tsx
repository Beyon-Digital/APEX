import React, { useState } from 'react';
import type { BrokerAccess } from '../../lib/brokerAccess';
import { formatQuantity } from '../../lib/format';
import { isWorking, orderKey, sideLabel } from '../../lib/orders';
import { cancelOrder } from '../../lib/tauri';
import type { OrderDto } from '../../lib/types';
import { useNotificationStore } from '../../stores/notificationStore';
import { ConfirmDialog } from '../app/ConfirmDialog';

interface Props {
  /** The orders that were asked about. Orders that appear later are never added. */
  keys: string[];
  /** Every order as it is now. */
  orders: OrderDto[];
  access: (brokerId: string) => BrokerAccess;
  onClose: () => void;
  onDone: () => void;
}

const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`;

/** Cancel several working orders, one `cancel_order` at a time, and say which could not be. */
export const CancelAllDialog: React.FC<Props> = ({ keys, orders, access, onClose, onDone }) => {
  const [cancelled, setCancelled] = useState<ReadonlySet<string>>(new Set());
  const [failed, setFailed] = useState<ReadonlyMap<string, string>>(new Map());
  const [ran, setRan] = useState(false);
  const [busy, setBusy] = useState(false);

  const wanted = new Set(keys);
  const pending = orders.filter((order) => wanted.has(orderKey(order)) && !cancelled.has(orderKey(order)) && isWorking(order));
  const live = pending.filter((order) => access(order.broker_id).live).length;

  const run = async () => {
    setBusy(true);
    const done = new Set(cancelled);
    const errors = new Map<string, string>();
    for (const order of pending) {
      try {
        await cancelOrder(order.id, order.broker_id);
        done.add(orderKey(order));
      } catch (err) {
        errors.set(orderKey(order), err instanceof Error ? err.message : String(err));
      }
      setCancelled(new Set(done));
    }
    setFailed(errors);
    setRan(true);
    setBusy(false);
    onDone();
    if (errors.size === 0) {
      useNotificationStore.getState().notify({ title: 'Orders cancelled', detail: `${plural(done.size, 'order')} cancelled.`, tone: 'success', goTo: 'blotter' });
      onClose();
    }
  };

  return (
    <ConfirmDialog
      open
      onOpenChange={(open) => { if (!open) onClose(); }}
      title="Cancel working orders?"
      description={
        <>
          <p>
            {pending.length === 0 ? 'None of these orders is still working.' : `${plural(pending.length, 'working order')}, cancelled one at a time.`}
            {live > 0 && ` ${live} of them ${live === 1 ? 'is' : 'are'} live.`}
          </p>
          <p className="mt-2">This does not halt trading, and does not reach orders APEX does not know about. The kill switch does both.</p>
        </>
      }
      mode={live > 0 ? 'live' : 'paper'}
      confirmLabel={busy ? 'Cancelling…' : ran ? 'Try again' : `Cancel ${plural(pending.length, 'order')}`}
      cancelLabel={ran ? 'Close' : 'Keep orders'}
      dangerous
      busy={busy}
      confirmDisabled={pending.length === 0}
      error={ran && failed.size > 0 ? `${cancelled.size} cancelled, ${failed.size} not cancelled.` : null}
      onConfirm={() => void run()}
    >
      <ul className="mt-4 max-h-48 divide-y divide-border overflow-y-auto border-y border-border text-xs tabular-nums">
        {pending.map((order) => {
          const reason = failed.get(orderKey(order));
          return (
            <li key={orderKey(order)} className="py-1 text-text" data-testid="cancel-all-row">
              <span className="flex justify-between gap-3">
                <span>{sideLabel(order.side)} {formatQuantity(order.quantity - order.filled_qty)} {order.symbol}</span>
                <span className="text-text-2">{access(order.broker_id).name}</span>
              </span>
              {reason && <span className="block break-words text-danger">{reason}</span>}
            </li>
          );
        })}
      </ul>
    </ConfirmDialog>
  );
};
