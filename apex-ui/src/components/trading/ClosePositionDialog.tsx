import React, { useEffect, useRef, useState } from 'react';
import { useOrderPreview } from '../../hooks/useOrderPreview';
import type { BrokerAccess } from '../../lib/brokerAccess';
import { formatQuantity } from '../../lib/format';
import { sessionBlock } from '../../lib/orderRequest';
import { isWorking, sideLabel } from '../../lib/orders';
import { refreshPositions } from '../../lib/positions';
import { closePosition, previewClosePosition } from '../../lib/tauri';
import type { ClosePositionRequestDto, ClosePreviewDto, NewOrderRequestDto, PositionDto } from '../../lib/types';
import { useNotificationStore } from '../../stores/notificationStore';
import { useOrderStore } from '../../stores/orderStore';
import { Input } from '../ui/input';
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

/** The close a described order stands for: it names the position, whose side is the other one. */
const closeOf = (position: PositionDto, order: NewOrderRequestDto): ClosePositionRequestDto => ({
  broker_id: position.broker_id,
  symbol: position.symbol,
  exchange: position.exchange ?? null,
  product: position.product ?? null,
  side: sideLabel(order.side) === 'Sell' ? 'Buy' : 'Sell',
  quantity: order.quantity,
});

/**
 * Close a position, previewed and confirmed like any order. The backend sends a market order on
 * the other side that can only reduce this position, with the position's own product.
 */
export const ClosePositionDialog: React.FC<Props> = ({ position, current, access, onClose }) => {
  const flow = useOrderPreview<ClosePreviewDto>({
    preview: (order) => previewClosePosition(closeOf(position, order)),
    send: (order, confirmationId) => closePosition(closeOf(position, order), confirmationId),
  });
  const held = Math.abs((current ?? position).quantity);
  const short = sideLabel((current ?? position).side) === 'Sell';
  const [quantity, setQuantity] = useState(String(held));
  const openOrders = useOrderStore((s) => s.openOrders);
  const working = openOrders.filter((o) => o.symbol === position.symbol && o.broker_id === position.broker_id && isWorking(o)).length;

  const size = Number(quantity);
  const problem = quantity.trim() === '' || !Number.isFinite(size) || size <= 0 ? 'Enter a quantity above zero.'
    : size > held ? `The position is ${formatQuantity(held)}: a close cannot be larger.`
      : null;
  const block = !current ? 'This position is no longer open, so there is nothing to close.' : access.blocked ?? sessionBlock(access);
  const draft: NewOrderRequestDto | null = !block && !problem
    ? {
      symbol: position.symbol, side: short ? 'buy' : 'sell', order_type: 'market', quantity: size,
      price: null, stop_price: null, broker_id: position.broker_id, tag: null, product: position.product ?? null,
    }
    : null;

  // There is nothing to choose, so the preview is asked for straight away: once, for the
  // position as it was when the dialog opened.
  const first = useRef(draft);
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

  const covered = flow.preview?.working ?? 0;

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
        <form className="mt-4" onSubmit={(e) => e.preventDefault()}>
          <label className="block text-sm font-medium text-text">Quantity to close
            <Input
              type="number" min="0" step="any" max={held} value={quantity} aria-invalid={Boolean(problem)}
              onChange={(e) => { setQuantity(e.target.value); reset(); }}
              // Enter asks for a preview; only the button under it sends.
              onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); if (draft) void ask(draft, access.live); } }}
              className="mt-1 tabular-nums"
            />
          </label>
          {problem && <p className="mt-2 text-sm text-danger">{problem}</p>}
        </form>
      }
      note={
        <>
          {covered > 0 && (
            <p className="mt-3 text-sm tabular-nums text-text">Working orders already cover {formatQuantity(covered)} of the {formatQuantity(flow.preview?.held ?? held)}.</p>
          )}
          {working > 0 && (
            <p className="mt-3 text-sm text-text">{working === 1 ? '1 order' : `${working} orders`} on {position.symbol} {working === 1 ? 'is' : 'are'} still working and {working === 1 ? 'is' : 'are'} not cancelled by this.</p>
          )}
        </>
      }
    />
  );
};
