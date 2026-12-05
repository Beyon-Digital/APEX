import React, { useEffect, useRef, useState } from 'react';
import type { BrokerAccess } from '../../lib/brokerAccess';
import { formatPrice, formatQuantity } from '../../lib/format';
import { hasLimitPrice, isWorking, orderTypeLabel, sideLabel } from '../../lib/orders';
import { modifyOrder } from '../../lib/tauri';
import type { OrderDto } from '../../lib/types';
import { useLiveStore } from '../../stores/liveStore';
import { useNotificationStore } from '../../stores/notificationStore';
import { useRiskStore } from '../../stores/riskStore';
import { ConfirmDialog } from '../app/ConfirmDialog';
import { Input } from '../ui/input';
import { LiveBlockNotice } from './LiveBlockNotice';

interface Props {
  /** The order as it is now; events keep it current while the dialog is open. */
  order: OrderDto;
  access: BrokerAccess;
  onClose: () => void;
  onModified: () => void;
}

const positive = (value: string) => value.trim() !== '' && Number.isFinite(Number(value)) && Number(value) > 0;

/**
 * Change a working order's quantity or limit price. A paper change is saved in one step; a live one
 * needs live trading armed, and is reviewed before the button that sends it.
 */
export const ModifyOrderDialog: React.FC<Props> = ({ order, access, onClose, onModified }) => {
  const armed = useLiveStore((s) => s.status.armed);
  const cap = useLiveStore((s) => s.status.max_qty_per_order);
  const halted = useLiveStore((s) => s.status.halted);
  const riskHalted = useRiskStore((s) => s.status.is_halted);
  const withPrice = hasLimitPrice(order.order_type);
  const [quantity, setQuantity] = useState(String(order.quantity));
  const [price, setPrice] = useState(order.price == null ? '' : String(order.price));
  const [reviewing, setReviewing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const quantityRef = useRef<HTMLInputElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);

  // A review is of one state of the order: if that moves, look again.
  useEffect(() => { setReviewing(false); }, [order.quantity, order.price, order.filled_qty, order.status]);
  useEffect(() => { if (reviewing) cancelRef.current?.focus(); }, [reviewing]);

  const newQuantity = Number(quantity) === order.quantity ? null : Number(quantity);
  const newPrice = !withPrice || Number(price) === order.price ? null : Number(price);
  const valid = positive(quantity) && (!withPrice || positive(price));
  const changed = newQuantity !== null || newPrice !== null;

  const quantityProblem = positive(quantity) && Number(quantity) <= order.filled_qty
    ? `Quantity must be more than the ${formatQuantity(order.filled_qty)} already filled.`
    : access.live && cap > 0 && newQuantity !== null && newQuantity > cap
      ? `Above the live limit of ${formatQuantity(cap)} per order.`
      : null;
  const needsArming = access.live && !armed;
  const block = !isWorking(order) ? 'This order is no longer working, so it cannot be changed.'
    : access.blocked ? access.blocked
      : access.live && (halted || riskHalted) ? 'Trading is halted by the risk engine. Live orders cannot be changed until the halt is reset.'
        : needsArming ? 'Live trading is not armed.'
          : null;
  const ready = valid && changed && !quantityProblem && !block;

  const proceed = async () => {
    if (!ready || busy) return;
    if (access.live && !reviewing) {
      setError(null);
      setReviewing(true);
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await modifyOrder(order.id, order.broker_id, newQuantity, newPrice);
      useNotificationStore.getState().notify({ title: 'Order changed', detail: `${sideLabel(order.side)} ${order.symbol} on ${access.name}`, tone: 'success', goTo: 'blotter' });
      onModified();
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setReviewing(false);
    } finally {
      setBusy(false);
    }
  };

  const onEnter = (event: React.KeyboardEvent) => {
    if (event.key !== 'Enter') return;
    event.preventDefault();
    void proceed();
  };

  return (
    <ConfirmDialog
      open
      onOpenChange={(open) => { if (!open) onClose(); }}
      title={access.live ? 'Change live order' : 'Change paper order'}
      description={
        <p>
          {sideLabel(order.side)} {order.symbol}, {orderTypeLabel(order.order_type).toLowerCase()}, on {access.name}.
          {access.live ? ' The change goes to the real market.' : ' Simulated.'}
        </p>
      }
      mode={access.live ? 'live' : 'paper'}
      testIds={{ content: 'modify-order-dialog' }}
      initialFocus={quantityRef}
      cancelRef={cancelRef}
      confirmLabel={!access.live ? 'Save change' : reviewing ? 'Modify live order' : 'Review change'}
      dangerous={access.live && reviewing}
      confirmDisabled={!ready}
      busy={busy}
      error={error}
      onConfirm={() => void proceed()}
    >
      {reviewing ? (
        <dl className="mt-4 grid grid-cols-2 gap-x-4 gap-y-2 text-sm tabular-nums">
          <dt className="text-text-2">Quantity</dt>
          <dd>{newQuantity === null ? `${formatQuantity(order.quantity)}, unchanged` : `${formatQuantity(order.quantity)} to ${formatQuantity(newQuantity)}`}</dd>
          {withPrice && (
            <>
              <dt className="text-text-2">Limit price</dt>
              <dd>{newPrice === null ? 'Unchanged' : `${order.price == null ? 'none' : formatPrice(order.price, order.symbol)} to ${formatPrice(newPrice, order.symbol)}`}</dd>
            </>
          )}
        </dl>
      ) : (
        <div className="mt-4 grid grid-cols-2 gap-3">
          <label className="block text-sm font-medium text-text">Quantity
            <Input ref={quantityRef} type="number" min="0" step="any" value={quantity} aria-invalid={Boolean(quantityProblem) || !positive(quantity)}
              onChange={(e) => { setQuantity(e.target.value); setError(null); }} onKeyDown={onEnter} className="mt-1 tabular-nums" />
          </label>
          {withPrice && (
            <label className="block text-sm font-medium text-text">Limit price
              <Input type="number" min="0" step="any" value={price} aria-invalid={!positive(price)}
                onChange={(e) => { setPrice(e.target.value); setError(null); }} onKeyDown={onEnter} className="mt-1 tabular-nums" />
            </label>
          )}
        </div>
      )}
      {quantityProblem && <p className="mt-2 text-sm text-danger">{quantityProblem}</p>}
      {order.stop_price != null && (
        <p className="mt-2 text-xs text-text-3">
          Stop trigger {formatPrice(order.stop_price, order.symbol)}. The stop trigger cannot be changed here: cancel and place a new order.
        </p>
      )}
      {block && <LiveBlockNotice message={block} arm={needsArming && block === 'Live trading is not armed.'} armTestId="modify-arm" />}
    </ConfirmDialog>
  );
};
