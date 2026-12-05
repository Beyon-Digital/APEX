import React, { useEffect, useRef, useState } from 'react';
import { useOrderPreview } from '../../hooks/useOrderPreview';
import type { BrokerAccess } from '../../lib/brokerAccess';
import { formatQuantity } from '../../lib/format';
import { buildOrder, orderFields, sessionBlock } from '../../lib/orderRequest';
import { isWorking, sideLabel } from '../../lib/orders';
import { refreshPositions } from '../../lib/positions';
import type { PositionDto } from '../../lib/types';
import { useNotificationStore } from '../../stores/notificationStore';
import { useOrderStore } from '../../stores/orderStore';
import { Input } from '../ui/input';
import { Select } from '../ui/select';
import { OrderPreviewDialog } from './OrderPreviewDialog';

interface Props {
  /** The position that was asked about. */
  position: PositionDto;
  /** The same position as it is now, or `undefined` once it has gone. */
  current: PositionDto | undefined;
  access: BrokerAccess;
  onClose: () => void;
}

const shape = (position: PositionDto | undefined) => (position ? `${sideLabel(position.side)}:${Math.abs(position.quantity)}` : 'gone');

/**
 * Close a position with a market order on the other side, previewed and confirmed like any other.
 * A position does not say which product opened it, so the broker's extra fields are chosen by hand.
 */
export const ClosePositionDialog: React.FC<Props> = ({ position, current, access, onClose }) => {
  const flow = useOrderPreview();
  const held = Math.abs((current ?? position).quantity);
  const short = sideLabel((current ?? position).side) === 'Sell';
  const fields = orderFields(access);
  const [quantity, setQuantity] = useState(String(held));
  const [chosen, setChosen] = useState<Record<string, string>>({});
  const openOrders = useOrderStore((s) => s.openOrders);
  const working = openOrders.filter((o) => o.symbol === position.symbol && o.broker_id === position.broker_id && isWorking(o)).length;

  const size = Number(quantity);
  const problem = quantity.trim() === '' || !Number.isFinite(size) || size <= 0 ? 'Enter a quantity above zero.'
    : size > held ? `The position is ${formatQuantity(held)}: a close cannot be larger.`
      : null;
  const block = !current ? 'This position is no longer open, so there is nothing to close.' : access.blocked ?? sessionBlock(access);
  const draft = !block && !problem && fields.every((field) => chosen[field.key])
    ? buildOrder({ symbol: position.symbol, side: short ? 'buy' : 'sell', order_type: 'market', quantity: size, price: null, stop_price: null, broker_id: position.broker_id }, fields, chosen)
    : null;

  // With nothing to choose, the preview is asked for straight away: once, for the position as it
  // was when the dialog opened.
  const first = useRef(fields.length === 0 ? draft : null);
  const { ask, reset } = flow;
  useEffect(() => {
    const request = first.current;
    first.current = null;
    if (request) void ask(request, access.live);
  }, [ask, access.live]);

  const seen = useRef(shape(position));
  useEffect(() => {
    const now = shape(current);
    if (now === seen.current) return;
    seen.current = now;
    if (current) setQuantity(String(Math.abs(current.quantity)));
    reset('changed');
  }, [current, reset]);

  const edit = (apply: () => void) => { apply(); reset(); };

  return (
    <OrderPreviewDialog
      title={access.live ? 'Close live position' : 'Close paper position'}
      access={access}
      flow={flow}
      draft={draft}
      block={block}
      changed={`The position changed: it is now ${formatQuantity(held)} ${short ? 'short' : 'long'}. Preview again.`}
      sendLabel={access.live ? 'Send live close order' : 'Send paper close order'}
      testIds={{ content: 'close-position-dialog' }}
      onClose={onClose}
      onSent={(_, request) => {
        useNotificationStore.getState().notify({ title: 'Close order sent', detail: `${sideLabel(request.side)} ${formatQuantity(request.quantity)} ${request.symbol} on ${access.name}. See the blotter for its state.`, tone: 'success', goTo: 'blotter' });
        void refreshPositions();
        onClose();
      }}
      inputs={
        <form className="mt-4 grid grid-cols-2 gap-3" onSubmit={(e) => e.preventDefault()}>
          <label className="block text-sm font-medium text-text">Quantity to close
            <Input
              type="number" min="0" step="any" max={held} value={quantity} aria-invalid={Boolean(problem)}
              onChange={(e) => edit(() => setQuantity(e.target.value))}
              // Enter asks for a preview; only the button under it sends.
              onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); if (draft) void ask(draft, access.live); } }}
              className="mt-1 tabular-nums"
            />
          </label>
          {fields.map((field) => (
            <label key={field.key} className="block text-sm font-medium text-text">{field.label}
              <Select value={chosen[field.key] ?? ''} onChange={(e) => edit(() => setChosen((c) => ({ ...c, [field.key]: e.target.value })))} className="mt-1">
                <option value="" disabled>Choose…</option>
                {field.options.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
              </Select>
            </label>
          ))}
          {problem && <p className="col-span-2 text-sm text-danger">{problem}</p>}
        </form>
      }
      note={
        <>
          {fields.length > 0 && (
            <p className="mt-3 text-sm text-text">A position does not say how it was opened. Check {fields.map((f) => f.label.toLowerCase()).join(' and ')} with {access.name}: the wrong choice opens a new position instead of closing this one.</p>
          )}
          {working > 0 && (
            <p className="mt-3 text-sm text-text">{working === 1 ? '1 order' : `${working} orders`} on {position.symbol} {working === 1 ? 'is' : 'are'} still working and {working === 1 ? 'is' : 'are'} not cancelled by this.</p>
          )}
        </>
      }
    />
  );
};
