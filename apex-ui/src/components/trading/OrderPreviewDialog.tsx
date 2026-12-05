import React, { useRef } from 'react';
import { CircleAlert } from 'lucide-react';
import type { OrderPreviewFlow, PreviewStatus } from '../../hooks/useOrderPreview';
import type { BrokerAccess } from '../../lib/brokerAccess';
import { currencyOf, formatPrice } from '../../lib/format';
import { describeOrder, orderFields } from '../../lib/orderRequest';
import type { NewOrderRequestDto } from '../../lib/types';
import { useLiveStore } from '../../stores/liveStore';
import { ConfirmDialog } from '../app/ConfirmDialog';
import { LiveBlockNotice } from './LiveBlockNotice';

interface Props {
  title: string;
  access: BrokerAccess;
  flow: OrderPreviewFlow;
  /** The order as the inputs stand, or `null` while they do not make one. */
  draft: NewOrderRequestDto | null;
  /** Why nothing may be previewed or sent. */
  block: string | null;
  /** Why the last preview no longer holds, when what it described has changed. */
  changed?: string;
  inputs?: React.ReactNode;
  /** Something to know before sending. */
  note?: React.ReactNode;
  sendLabel: string;
  onClose: () => void;
  onSent: (orderId: string, request: NewOrderRequestDto) => void;
  testIds?: { content?: string; confirm?: string; cancel?: string };
}

const VOID: Partial<Record<PreviewStatus, string>> = {
  expired: 'The confirmation expired. Preview again.',
  disarmed: 'Live trading was disarmed, which voids the confirmation. Preview again.',
};

/**
 * Show what an order would do and send it only from a preview that still holds. Focus starts on
 * Cancel, and returns there after each preview, so pressing Enter again never sends.
 */
export const OrderPreviewDialog: React.FC<Props> = ({
  title, access, flow, draft, block, changed, inputs, note, sendLabel, onClose, onSent, testIds,
}) => {
  const armed = useLiveStore((s) => s.status.armed);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const ready = flow.status === 'ready' && !block;
  const shown = flow.request ?? draft;

  const preview = async () => {
    if (!draft || block || flow.busy) return;
    await flow.ask(draft, access.live);
    cancelRef.current?.focus();
  };
  const send = async () => {
    const request = flow.request;
    const id = await flow.send();
    if (id !== null && request) onSent(id, request);
    else cancelRef.current?.focus();
  };

  const warnings = flow.preview?.warnings ?? [];
  const void_ = flow.status === 'changed' ? changed : VOID[flow.status];
  const needsArming = access.live && !armed && (flow.status === 'refused' || flow.status === 'disarmed');
  const value = flow.preview?.estimated_value;
  const confirmLabel = ready ? (flow.busy === 'sending' ? 'Sending…' : sendLabel)
    : flow.busy === 'previewing' ? 'Previewing…'
      : flow.status === 'none' ? 'Preview' : 'Preview again';

  return (
    <ConfirmDialog
      open
      onOpenChange={(open) => { if (!open) onClose(); }}
      title={title}
      description={<p>{access.live ? `This goes to the real market through ${access.name}.` : 'Simulated. Nothing reaches a market.'}</p>}
      mode={access.live ? 'live' : 'paper'}
      testIds={testIds}
      cancelRef={cancelRef}
      confirmLabel={confirmLabel}
      dangerous={ready && access.live}
      confirmDisabled={flow.busy !== null || (!ready && (!draft || Boolean(block)))}
      busy={flow.busy === 'sending'}
      error={flow.error}
      onConfirm={() => void (ready ? send() : preview())}
    >
      {inputs}
      {shown && (
        <dl className="mt-4 grid grid-cols-2 gap-x-4 gap-y-1 text-sm tabular-nums text-text">
          <dt className="text-text-2">Order</dt>
          <dd className="break-words font-semibold">{describeOrder(shown)}</dd>
          <dt className="text-text-2">Account</dt>
          <dd>{access.name}</dd>
          {shown.price != null && (<><dt className="text-text-2">Limit price</dt><dd>{formatPrice(shown.price, shown.symbol)}</dd></>)}
          {shown.stop_price != null && (<><dt className="text-text-2">Stop trigger</dt><dd>{formatPrice(shown.stop_price, shown.symbol)}</dd></>)}
          {access.adapter?.execution?.time_in_force.includes('day') && (<><dt className="text-text-2">Time in force</dt><dd>Day</dd></>)}
          {orderFields(access).map((field) => {
            const chosen = (shown as unknown as Record<string, unknown>)[field.key];
            // A value the broker reports but does not offer is still shown, as it stands.
            const label = field.options.find((option) => option.value === chosen)?.label ?? (typeof chosen === 'string' ? chosen : null);
            return label ? <React.Fragment key={field.key}><dt className="text-text-2">{field.label}</dt><dd>{label}</dd></React.Fragment> : null;
          })}
          <dt className="text-text-2">Estimated value</dt>
          <dd>{flow.busy === 'previewing' ? <span className="block h-4 w-24 rounded bg-surface-2" /> : value != null ? `${formatPrice(value, shown.symbol)} ${currencyOf(shown.symbol)}` : '—'}</dd>
        </dl>
      )}
      {note}
      {ready && flow.secondsLeft !== null && <p className="mt-3 text-xs tabular-nums text-text-3">Confirmation expires in {flow.secondsLeft}s.</p>}
      {ready && warnings.length > 0 && (
        <p className="mt-3 flex items-start gap-2 text-sm text-text"><CircleAlert size={16} strokeWidth={1.5} className="mt-0.5 shrink-0" aria-hidden="true" />{warnings.join(' ')}</p>
      )}
      {block && <LiveBlockNotice message={block} />}
      {!block && flow.status === 'refused' && <LiveBlockNotice message={warnings.join(' ') || 'This order cannot be confirmed right now.'} arm={needsArming} armTestId="preview-arm" />}
      {!block && void_ && <LiveBlockNotice message={void_} arm={needsArming} armTestId="preview-arm" />}
    </ConfirmDialog>
  );
};
