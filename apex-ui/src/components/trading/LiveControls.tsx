import React, { useCallback, useEffect, useState } from 'react';
import { getRiskStatus, killSwitch, setLiveArmed } from '../../lib/tauri';
import { useLiveStore } from '../../stores/liveStore';
import { useArmStore } from '../../stores/armStore';
import { useNotificationStore } from '../../stores/notificationStore';
import { useRiskStore } from '../../stores/riskStore';
import { Button } from '../ui/button';
import { OctagonX } from 'lucide-react';

/**
 * Live-trading arm toggle and kill switch, shown in the status strip.
 * Ctrl+Shift+K triggers the kill switch from anywhere.
 */
export const LiveControls: React.FC = () => {
  const status = useLiveStore((s) => s.status);
  const setStatus = useLiveStore((s) => s.setStatus);
  const [busy, setBusy] = useState(false);

  const askToArm = useArmStore((s) => s.ask);

  // Arming asks first; disarming is immediate.
  const toggleArmed = useCallback(async () => {
    if (!status.armed) {
      askToArm();
      return;
    }
    setBusy(true);
    try {
      setStatus(await setLiveArmed(false));
    } catch (err) {
      useNotificationStore.getState().notify({ title: 'Could not disarm', detail: err instanceof Error ? err.message : String(err), tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }, [askToArm, setStatus, status.armed]);

  const stopEverything = useCallback(async () => {
    setBusy(true);
    const { notify } = useNotificationStore.getState();
    try {
      const result = await killSwitch();
      setStatus({ ...useLiveStore.getState().status, armed: false, halted: true });
      notify({
        title: 'Kill switch used',
        detail: result.failed.length > 0
          ? `Cancelled ${result.cancelled.length} live order(s); ${result.failed.length} could not be cancelled. Check your broker.`
          : `Trading halted and ${result.cancelled.length} live order(s) cancelled. Positions are left open.`,
        tone: result.failed.length > 0 ? 'danger' : 'info',
        goTo: 'blotter',
      });
      // Show the halt now rather than at the next poll.
      const risk = await getRiskStatus();
      if (typeof risk?.session_pnl === 'number') useRiskStore.getState().setStatus(risk);
    } catch (err) {
      notify({ title: 'Kill switch failed', detail: err instanceof Error ? err.message : String(err), tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }, [setStatus]);

  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.shiftKey && event.key.toLowerCase() === 'k') {
        // This chord means "stop everything" app-wide. Swallow it completely so the code
        // editor never also runs its own binding (Delete Line) on the same keypress.
        event.preventDefault();
        event.stopImmediatePropagation();
        void stopEverything();
      }
    };
    // Capture phase on window: the code editor handles Ctrl+Shift+K itself (Delete Line) and
    // stops the event, so a bubbling document listener would never see it there.
    window.addEventListener('keydown', handler, true);
    return () => window.removeEventListener('keydown', handler, true);
  }, [stopEverything]);

  return (
    <div className="flex shrink-0 items-center gap-2" data-testid="live-controls">
      <Button
        size="compact"
        variant={status.armed ? 'destructive' : 'secondary'}
        onClick={() => void toggleArmed()}
        disabled={busy}
        aria-pressed={status.armed}
        title={`Live orders today: ${status.orders_today}/${status.max_orders_per_day || '—'} · max qty ${status.max_qty_per_order || '—'}`}
        data-testid="live-arm-toggle"
        className={status.armed ? 'border-danger' : undefined}
      >
        {status.armed ? 'Live armed' : 'Live off'}
      </Button>
      <Button
        size="compact"
        variant="destructive"
        onClick={() => void stopEverything()}
        disabled={busy}
        title="Halt trading and cancel all working live orders (Ctrl+Shift+K)"
        data-testid="kill-switch"
        className="border-danger"
      >
        <OctagonX size={16} strokeWidth={1.5} aria-hidden="true" />
        Kill
      </Button>
    </div>
  );
};
