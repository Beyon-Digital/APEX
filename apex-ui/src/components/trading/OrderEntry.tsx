import React, { useCallback, useEffect, useRef, useState } from 'react';
import { CircleAlert, Radio } from 'lucide-react';
import { useOrderPreview } from '../../hooks/useOrderPreview';
import { useBrokerAccess, type BrokerAccess } from '../../lib/brokerAccess';
import { cn } from '../../lib/cn';
import { currencyOf, formatPrice } from '../../lib/format';
import { buildOrder, orderFields, sessionBlock } from '../../lib/orderRequest';
import { orderTypeLabel, sideLabel } from '../../lib/orders';
import type { NewOrderRequestDto } from '../../lib/types';
import { useArmStore } from '../../stores/armStore';
import { useBrokerStore } from '../../stores/brokerStore';
import { useCapabilityStore, useCapabilities } from '../../stores/capabilityStore';
import { useLiveStore } from '../../stores/liveStore';
import { useTicketStore } from '../../stores/ticketStore';
import { useUiStore } from '../../stores/uiStore';
import { SymbolField } from '../common/SymbolField';
import { Button } from '../ui/button';
import { PluginSourceNote } from '../plugins/PluginSourceNote';
import { fieldVariants } from '../ui/fieldStyles';
import { Input } from '../ui/input';
import { Select } from '../ui/select';
import { OrderPreviewDialog } from './OrderPreviewDialog';

interface OrderEntryProps {
  defaultSymbol?: string;
}

/** The order types this ticket can fill in. A broker may declare others (a trailing stop needs a
    trail, which `place_order` has no field for): those are not offered. */
const TICKET_TYPES = ['market', 'limit', 'stop', 'stop_limit'];

const positive = (value: string) => value.trim() !== '' && Number.isFinite(Number(value)) && Number(value) > 0;

const accountLabel = (access: BrokerAccess) => (!access.live ? 'Paper (simulated)'
  : access.adapter && !access.adapter.live_order_entry.allowed ? `${access.name} (no live orders)`
    : access.name);

/** When a resting paper order fills, in the simulator's own terms. */
function paperTrigger(type: string, buying: boolean): string | null {
  const limit = buying ? 'at or below' : 'at or above';
  const stop = buying ? 'at or above' : 'at or below';
  if (type === 'limit') return `Fills when the last price is ${limit} your limit.`;
  if (type === 'stop') return `Triggers when the last price is ${stop} your stop, then fills at market.`;
  if (type === 'stop_limit') return `Triggers when the last price is ${stop} your stop; then waits for a price ${limit} your limit.`;
  return null;
}

const label = 'block min-w-0 text-xs font-medium text-text-2';

/**
 * The order ticket. What a broker accepts comes from its capabilities, never from its id. Every
 * order is previewed and then confirmed, and a live ticket looks like nothing else.
 */
export const OrderEntry: React.FC<OrderEntryProps> = ({ defaultSymbol }) => {
  const [symbol, setSymbol] = useState(defaultSymbol ?? '');
  const [side, setSide] = useState<'buy' | 'sell'>('buy');
  const [type, setType] = useState('market');
  const [quantity, setQuantity] = useState('');
  const [price, setPrice] = useState('');
  const [stopPrice, setStopPrice] = useState('');
  const [chosen, setChosen] = useState<Record<string, string>>({});
  const [result, setResult] = useState<{ type: 'success' | 'error'; message: string } | null>(null);
  const [confirming, setConfirming] = useState<NewOrderRequestDto | null>(null);

  const connections = useBrokerStore((s) => s.connections);
  const activeBrokerId = useBrokerStore((s) => s.activeBrokerId);
  const setActiveBrokerId = useBrokerStore((s) => s.setActiveBrokerId);
  const armed = useLiveStore((s) => s.status.armed);
  const askToArm = useArmStore((s) => s.ask);
  const capabilities = useCapabilities();
  const accessOf = useBrokerAccess();
  const flow = useOrderPreview();

  const accounts = connections.filter((c) => c.mode === 'paper' || c.execution_available);
  const activeId = accounts.some((c) => c.broker_id === activeBrokerId) ? activeBrokerId : accounts[0]?.broker_id ?? activeBrokerId;
  const access = accessOf(activeId);
  const known = capabilities.status === 'ready';
  const types = (access.adapter?.execution?.order_types ?? []).filter((t) => TICKET_TYPES.includes(t));
  const fields = orderFields(access);
  // A field starts on the broker's first option until another is picked.
  const values = Object.fromEntries(fields.map((field) => [
    field.key, field.options.some((o) => o.value === chosen[field.key]) ? chosen[field.key] : field.options[0]?.value ?? '',
  ]));

  const needsLimit = type === 'limit' || type === 'stop_limit';
  const needsStop = type === 'stop' || type === 'stop_limit';
  const blocked = known ? access.blocked : null;
  const session = known && !blocked ? sessionBlock(access) : null;
  const draft = known && !blocked && !session && types.includes(type) && symbol.trim() && positive(quantity)
    && (!needsLimit || positive(price)) && (!needsStop || positive(stopPrice))
    ? buildOrder({
      symbol: symbol.trim().toUpperCase(), side, order_type: type, quantity: Number(quantity),
      price: needsLimit ? Number(price) : null, stop_price: needsStop ? Number(stopPrice) : null, broker_id: activeId,
    }, fields, values)
    : null;

  useEffect(() => {
    if (defaultSymbol) setSymbol(defaultSymbol);
  }, [defaultSymbol]);

  // A type the chosen broker does not take is dropped, not kept out of sight.
  const offered = types.join();
  useEffect(() => {
    if (offered && !offered.split(',').includes(type)) setType(offered.split(',')[0]);
  }, [offered, type]);

  // Another panel may ask for the ticket ("Place an order").
  const symbolBox = useRef<HTMLLabelElement>(null);
  const focusWanted = useTicketStore((s) => s.focusWanted);
  useEffect(() => {
    if (!focusWanted) return;
    symbolBox.current?.querySelector('input')?.focus();
    useTicketStore.getState().focused();
  }, [focusWanted]);

  // Anything typed makes the last answer, and any preview on its way, out of date.
  const { reset, ask } = flow;
  const edit = useCallback(<T,>(set: (value: T) => void) => (value: T) => { set(value); setResult(null); reset(); }, [reset]);

  const asking = useRef(false);
  const review = async () => {
    if (!draft || asking.current) return;
    asking.current = true;
    setResult(null);
    const held = await ask(draft, access.live);
    asking.current = false;
    if (!held) return; // the failure is shown from the flow
    if (held.live && !held.preview.confirmation_id) {
      reset();
      setResult({ type: 'error', message: held.preview.warnings.join(' ') || 'This order cannot be confirmed right now.' });
      return;
    }
    setConfirming(draft);
  };

  const closePreview = () => {
    const refused = flow.error;
    setConfirming(null);
    reset();
    if (refused) setResult({ type: 'error', message: refused });
  };

  // The preview speaks for the broker its order names, even if the ticket's account moves under it.
  const confirmingAt = confirming ? accessOf(confirming.broker_id) : access;
  const error = confirming ? null : flow.error ?? (result?.type === 'error' ? result.message : null);
  const estimate = needsLimit && positive(quantity) && positive(price) ? Number(quantity) * Number(price) : null;
  const help = paperTrigger(type, side === 'buy');
  const action = `${sideLabel(side)}${symbol.trim() ? ` ${symbol.trim()}` : ''}${access.live ? ' live' : ''}…`;

  return (
    <form
      onSubmit={(event) => { event.preventDefault(); void review(); }}
      className={cn('flex h-full min-h-0 flex-col overflow-y-auto px-3 pt-2', access.live && 'rounded border-2 border-danger')}
      data-testid="order-entry-panel"
      data-mode={access.live ? 'live' : 'paper'}
      noValidate
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-sm font-semibold text-text">Place an order</h2>
        <Select size="compact" value={activeId} onChange={(e) => edit(setActiveBrokerId)(e.target.value)} aria-label="Execution account" className="w-auto min-w-24 max-w-48 flex-1" data-testid="order-broker-select">
          {accounts.map((c) => <option key={c.broker_id} value={c.broker_id}>{accountLabel(accessOf(c.broker_id))}</option>)}
        </Select>
      </div>

      {access.live ? (
        <div className="mt-2 flex shrink-0 items-center gap-2 border-b border-danger pb-1 text-xs" data-testid="order-live-banner">
          <Radio size={16} strokeWidth={1.5} className="shrink-0 text-danger" aria-hidden="true" />
          <span className="min-w-0 flex-1">
            <span className="block break-words font-semibold text-danger" data-testid="order-mode">Live: {access.name}</span>
            <span className="block text-text">{blocked ? 'No orders can be sent through this account.' : armed ? 'Armed. Orders go to the real market.' : 'Live trading is not armed.'}</span>
          </span>
          {!armed && !blocked && <Button size="compact" onClick={askToArm} data-testid="order-arm-live">Arm</Button>}
        </div>
      ) : (
        <p className="mt-1 text-xs text-text-3" data-testid="order-mode">Paper, simulated</p>
      )}

      <div className="mt-2 grid grid-cols-2 gap-2">
        <div className="grid grid-cols-2 gap-1" role="group" aria-label="Order side">
          {(['buy', 'sell'] as const).map((value) => (
            <Button
              key={value}
              size="compact"
              variant="ghost"
              onClick={() => edit(setSide)(value)}
              aria-pressed={side === value}
              data-testid={`order-side-${value}`}
              className={cn('border px-2', side !== value ? 'border-transparent'
                : value === 'buy' ? 'border-success bg-surface-2 font-semibold text-success hover:text-success'
                  : 'border-danger bg-surface-2 font-semibold text-danger hover:text-danger')}
            >
              {sideLabel(value)}
            </Button>
          ))}
        </div>
        {known ? (
          <Select size="compact" value={type.toUpperCase()} onChange={(e) => edit(setType)(e.target.value.toLowerCase())} aria-label="Order type" disabled={types.length === 0} data-testid="order-type-select">
            {types.map((t) => <option key={t} value={t.toUpperCase()}>{orderTypeLabel(t)}</option>)}
          </Select>
        ) : capabilities.status !== 'error' ? (
          <span className="h-8 rounded bg-surface-2" role="status" aria-label="Loading order options" data-testid="order-options-loading" />
        ) : null}
      </div>

      {capabilities.status === 'error' && (
        <div className="mt-2 flex items-center gap-2 text-sm">
          <p role="alert" className="min-w-0 flex-1 break-words text-danger">Could not load what brokers accept: {capabilities.error}</p>
          <Button size="compact" onClick={() => void useCapabilityStore.getState().load()}>Try again</Button>
        </div>
      )}

      <div className="mt-2 grid grid-cols-2 gap-2">
        <label ref={symbolBox} className={label}>Symbol
          <SymbolField value={symbol} onChange={(v) => edit(setSymbol)(v.toUpperCase())} ariaLabel="Symbol" placeholder="Symbol" testId="order-symbol-input" className={cn(fieldVariants({ size: 'compact' }), 'mt-1')} />
        </label>
        <label className={label}>Quantity
          <Input size="compact" type="number" min="0" step="any" value={quantity} onChange={(e) => edit(setQuantity)(e.target.value)} placeholder="0" className="mt-1 tabular-nums" data-testid="order-quantity-input" />
        </label>
        {needsStop && (
          <label className={label}>Stop trigger
            <Input size="compact" type="number" min="0" step="any" value={stopPrice} onChange={(e) => edit(setStopPrice)(e.target.value)} className="mt-1 tabular-nums" data-testid="order-stop-price-input" />
          </label>
        )}
        {needsLimit && (
          <label className={label}>Limit price
            <Input size="compact" type="number" min="0" step="any" value={price} onChange={(e) => edit(setPrice)(e.target.value)} className="mt-1 tabular-nums" data-testid="order-price-input" />
          </label>
        )}
        {fields.map((field) => (
          <label key={field.key} className={cn(label, 'col-span-2')}>{field.label}
            <Select size="compact" value={values[field.key]} onChange={(e) => edit(setChosen)({ ...chosen, [field.key]: e.target.value })} className="mt-1" data-testid={`order-${field.key}-select`}>
              {field.options.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
            </Select>
          </label>
        ))}
      </div>

      <PluginSourceNote symbol={symbol.trim().toUpperCase()} className="mt-2" />

      {access.adapter?.execution?.time_in_force.includes('day') && (
        <p className="mt-2 flex justify-between text-xs text-text-3"><span>Time in force</span><span data-testid="order-time-in-force">Day</span></p>
      )}
      {needsLimit && (
        <p className="mt-2 flex justify-between gap-2 text-xs text-text-3">
          <span>Estimated value</span>
          <span className="tabular-nums">{estimate === null ? '—' : `${formatPrice(estimate, symbol)} ${currencyOf(symbol)}`}</span>
        </p>
      )}

      {!access.live && !blocked && !session && (
        <div className="mt-2 space-y-1 text-xs text-text-3" data-testid="paper-account-note">
          {help && <p data-testid="paper-order-trigger">{help}</p>}
          <p>Paper funds and open orders reset on restart. Prices are used without currency conversion.</p>
        </div>
      )}

      {/* Stays in view however short the ticket is: why the button is off, and the last answer. */}
      <div className="sticky bottom-0 mt-auto flex shrink-0 flex-col gap-2 bg-surface pb-2 pt-2">
        {blocked && (
          <p role="status" className="flex items-start gap-2 text-xs text-text">
            <CircleAlert size={16} strokeWidth={1.5} className="shrink-0 text-danger" aria-hidden="true" />
            <span data-testid="order-broker-blocked">{blocked}</span>
          </p>
        )}
        {session && (
          <div className="flex items-start gap-2 text-xs text-text">
            <CircleAlert size={16} strokeWidth={1.5} className="shrink-0 text-danger" aria-hidden="true" />
            <p>
              <span data-testid="order-broker-warning">{session}</span>{' '}
              <Button variant="ghost" onClick={() => useUiStore.getState().openConnections('orders')} className="inline h-auto p-0 align-baseline text-xs text-accent underline hover:text-accent-hover" data-testid="order-open-connections">Open connections</Button>
            </p>
          </div>
        )}
        {result?.type === 'success' &&<div role="status" className="break-all text-xs text-success" data-testid="order-confirmation">{result.message}</div>}
        {error && (
          <div role="alert" className="flex items-start gap-2 text-xs text-danger" data-testid="order-error-message">
            <span className="min-w-0 flex-1 break-words">{error}</span>
            <Button size="compact" onClick={() => void review()} disabled={!draft}>Try again</Button>
          </div>
        )}
        {/* Left enabled while the preview is on its way, so that focus stays here for the dialog to return to. */}
        <Button
          type="submit"
          size="compact"
          variant={access.live ? 'destructive' : 'primary'}
          disabled={!draft}
          aria-busy={flow.busy === 'previewing'}
          className={cn('w-full', access.live && 'border-danger')}
          data-testid="order-submit-button"
        >
          <span className="truncate">{flow.busy === 'previewing' && !confirming ? 'Previewing…' : action}</span>
        </Button>
      </div>

      {confirming && (
        <OrderPreviewDialog
          title={confirmingAt.live ? 'Confirm live order' : 'Confirm paper order'}
          access={confirmingAt}
          flow={flow}
          draft={confirming}
          block={confirmingAt.blocked ?? sessionBlock(confirmingAt)}
          sendLabel={confirmingAt.live ? 'Send live order' : 'Place paper order'}
          testIds={{ content: 'order-confirm-dialog', confirm: 'order-confirm-submit', cancel: 'order-confirm-cancel' }}
          onClose={closePreview}
          onSent={(id) => {
            setConfirming(null);
            reset();
            setQuantity('');
            setPrice('');
            setStopPrice('');
            setResult({ type: 'success', message: `Submitted to ${confirmingAt.name}. See the blotter for its state. ID: ${id}` });
          }}
        />
      )}
    </form>
  );
};
