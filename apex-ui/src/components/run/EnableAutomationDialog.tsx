import React, { useCallback, useEffect, useRef, useState } from 'react';
import { useBrokerAccess } from '../../lib/brokerAccess';
import { formatQuantity } from '../../lib/format';
import { formatInterval } from '../../lib/runs';
import { previewEnableAutomation, setAutomationEnabled } from '../../lib/tauri';
import type { AutomationDto, AutomationPreviewDto } from '../../lib/types';
import { useLiveStore } from '../../stores/liveStore';
import { useRiskStore } from '../../stores/riskStore';
import { useRunStore } from '../../stores/runStore';
import { ConfirmDialog } from '../app/ConfirmDialog';

/** Everything that decides what a rule would do. The question is about exactly this. */
const definition = (r: AutomationDto) =>
  JSON.stringify([r.name, r.kind, r.symbol, r.model_id, r.interval_secs, r.quantity, r.threshold, r.broker_id, r.allow_short, r.enabled]);

const message = (err: unknown) => (err instanceof Error ? err.message : String(err));

interface Props {
  /** The rule as it was when the question was asked. */
  rule: AutomationDto;
  /** The rule as last read; `undefined` once it is gone. */
  current: AutomationDto | undefined;
  onClose: () => void;
  onSwitchedOn: () => void;
}

/** What the app answered when asked what would be switched on. */
interface Asked {
  preview: AutomationPreviewDto;
  at: number;
}

/**
 * Asked before a live automation is switched on, because from then on it orders without asking.
 * The app issues a short-lived confirmation for the rule as it stands, and switches it on only with
 * that. Its other gates (arming, caps, risk) apply to each order as before.
 */
export const EnableAutomationDialog: React.FC<Props> = ({ rule, current, onClose, onSwitchedOn }) => {
  const access = useBrokerAccess()(rule.broker_id);
  const live = useLiveStore((s) => s.status);
  const halted = useRiskStore((s) => s.status.is_halted) || live.halted;
  const noteSwitchedOn = useRunStore((s) => s.noteSwitchedOn);
  const [asked, setAsked] = useState<Asked | null>(null);
  const [asking, setAsking] = useState(true);
  const [disarmed, setDisarmed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const generation = useRef(0);
  const cancelRef = useRef<HTMLButtonElement>(null);

  const ask = useCallback(async () => {
    const mine = ++generation.current;
    setAsked(null);
    setAsking(true);
    setDisarmed(false);
    setError(null);
    try {
      const preview = await previewEnableAutomation(rule.id);
      if (mine !== generation.current) return;
      const at = Date.now();
      setNow(at);
      setAsked({ preview, at });
    } catch (err) {
      if (mine !== generation.current) return;
      setError(message(err));
    }
    setAsking(false);
  }, [rule.id]);

  useEffect(() => {
    void ask();
    return () => { generation.current += 1; };
  }, [ask]);

  // Disarming drops every confirmation.
  const wasArmed = useRef(live.armed);
  useEffect(() => {
    if (wasArmed.current && !live.armed) setDisarmed(true);
    wasArmed.current = live.armed;
  }, [live.armed]);

  useEffect(() => {
    if (!asked) return;
    const timer = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(timer);
  }, [asked]);

  const changed = !current || definition(current) !== definition(rule) || (asked !== null && definition(asked.preview.rule) !== definition(rule));
  const expiresAt = asked ? asked.at + asked.preview.expires_in_secs * 1000 : 0;
  const expired = asked !== null && now >= expiresAt;
  const confirmation = asked && !expired && !disarmed ? asked.preview.confirmation_id : null;
  /** Nothing can be sent from what is held: ask the app again. */
  const again = !asking && !changed && !confirmation;

  const confirm = async () => {
    if (again) {
      await ask();
      cancelRef.current?.focus();
      return;
    }
    if (!confirmation) return;
    // Checked at the moment of sending, not at the last tick.
    if (Date.now() >= expiresAt) { setNow(Date.now()); return; }
    setBusy(true);
    setError(null);
    try {
      if (!(await setAutomationEnabled(rule.id, true, confirmation))) throw new Error('The rule no longer exists.');
      noteSwitchedOn(rule.id);
      onSwitchedOn();
      onClose();
    } catch (err) {
      // The confirmation is spent, whatever went wrong.
      setAsked(null);
      setError(message(err));
      cancelRef.current?.focus();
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
      cancelRef={cancelRef}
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
          {!changed && !busy && asked && (disarmed || expired) && (
            <p role="alert" className="mt-2 text-text">
              {disarmed ? 'Live trading was disarmed, which voids the confirmation. Review again.' : 'The confirmation expired. Review again.'}
            </p>
          )}
          {!changed && confirmation && <p className="mt-3 text-xs tabular-nums text-text-3">Confirmation expires in {Math.max(Math.ceil((expiresAt - now) / 1000), 0)}s.</p>}
        </>
      }
      confirmLabel={asking ? 'Checking…' : again ? 'Review again' : 'Switch on live'}
      dangerous={Boolean(confirmation)}
      busy={busy}
      error={error}
      confirmDisabled={asking || changed || Boolean(access.blocked)}
      onConfirm={() => void confirm()}
      testIds={{ content: 'run-enable-dialog' }}
    />
  );
};
