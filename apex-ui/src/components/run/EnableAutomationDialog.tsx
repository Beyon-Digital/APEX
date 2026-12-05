import React, { useState } from 'react';
import { useBrokerAccess } from '../../lib/brokerAccess';
import { formatQuantity } from '../../lib/format';
import { formatInterval } from '../../lib/runs';
import { listAutomations, setAutomationEnabled } from '../../lib/tauri';
import type { AutomationDto } from '../../lib/types';
import { useLiveStore } from '../../stores/liveStore';
import { useRiskStore } from '../../stores/riskStore';
import { useRunStore } from '../../stores/runStore';
import { ConfirmDialog } from '../app/ConfirmDialog';

/** Everything that decides what a rule would do. The question is about exactly this. */
const definition = (r: AutomationDto) =>
  JSON.stringify([r.name, r.kind, r.symbol, r.model_id, r.interval_secs, r.quantity, r.threshold, r.broker_id, r.allow_short, r.enabled]);

interface Props {
  /** The rule as it was when the question was asked. */
  rule: AutomationDto;
  /** The rule as last read; `undefined` once it is gone. */
  current: AutomationDto | undefined;
  onClose: () => void;
  onSwitchedOn: () => void;
}

/**
 * Asked before a live automation is switched on, because from then on it orders without asking.
 * The backend's own gates (arming, caps, risk) apply to each order as before.
 */
export const EnableAutomationDialog: React.FC<Props> = ({ rule, current, onClose, onSwitchedOn }) => {
  const access = useBrokerAccess()(rule.broker_id);
  const live = useLiveStore((s) => s.status);
  const halted = useRiskStore((s) => s.status.is_halted) || live.halted;
  const noteSwitchedOn = useRunStore((s) => s.noteSwitchedOn);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [changedAtSend, setChangedAtSend] = useState(false);
  const changed = changedAtSend || !current || definition(current) !== definition(rule);

  const confirm = async () => {
    setBusy(true);
    setError(null);
    try {
      // Read once more: the list on screen may be a few seconds old.
      const latest = (await listAutomations()).find((r) => r.id === rule.id);
      if (!latest || definition(latest) !== definition(rule)) {
        setChangedAtSend(true);
        return;
      }
      if (!(await setAutomationEnabled(rule.id, true))) throw new Error('The rule no longer exists.');
      noteSwitchedOn(rule.id);
      onSwitchedOn();
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const quantity = formatQuantity(rule.quantity);
  const overCap = live.max_qty_per_order > 0 && rule.quantity > live.max_qty_per_order;
  return (
    <ConfirmDialog
      open
      onOpenChange={(open) => { if (!open) onClose(); }}
      title={`Switch on ${rule.name}?`}
      mode="live"
      description={
        <>
          <p className="font-semibold text-danger">Live · {access.name}</p>
          <p className="mt-2">
            Once on, it runs every {formatInterval(rule.interval_secs)} and can send market orders of up to {quantity} {rule.symbol} to {access.name} without
            asking again, when model {rule.model_id} is at least {rule.threshold} sure.
          </p>
          {rule.allow_short && <p className="mt-2">It may also open short positions, where live shorting is allowed in the config.</p>}
          <p className="mt-2 text-text">{live.armed ? 'Live trading is armed: its next order can reach the market.' : 'Live trading is disarmed: its orders are refused until you arm it.'}</p>
          {access.connection && !access.connection.authenticated && <p className="mt-2">{access.name} is not connected: its orders are refused until you log in.</p>}
          {halted && <p className="mt-2">Trading is halted: its orders are refused until the halt is reset.</p>}
          {live.max_qty_per_order > 0 && (
            <p className="mt-2">
              Live limits: {live.max_qty_per_order} units per order, {live.orders_today} of {live.max_orders_per_day} live orders used today.
              {overCap && ' Its quantity is over the per-order limit, so every order will be refused.'}
            </p>
          )}
          {access.blocked && <p role="alert" className="mt-2 text-danger">{access.blocked}</p>}
          {changed && !busy && <p role="alert" className="mt-2 text-danger">This rule changed or is gone. Close this and look at it again.</p>}
        </>
      }
      confirmLabel="Switch on live"
      dangerous
      busy={busy}
      error={error}
      confirmDisabled={changed || Boolean(access.blocked)}
      onConfirm={() => void confirm()}
      testIds={{ content: 'run-enable-dialog' }}
    />
  );
};
