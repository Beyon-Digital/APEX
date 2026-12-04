import React, { useCallback, useEffect, useState } from 'react';
import { disarmLive, stopEverything } from '../../lib/liveActions';
import { useLiveStore } from '../../stores/liveStore';
import { useArmStore } from '../../stores/armStore';
import { Button } from '../ui/button';
import { OctagonX } from 'lucide-react';

/**
 * Live-trading arm toggle and kill switch, shown in the status strip.
 * Ctrl+Shift+K triggers the kill switch from anywhere.
 */
export const LiveControls: React.FC = () => {
  const status = useLiveStore((s) => s.status);
  const [busy, setBusy] = useState(false);

  const askToArm = useArmStore((s) => s.ask);

  const whileBusy = useCallback(async (action: () => Promise<void>) => {
    setBusy(true);
    try {
      await action();
    } finally {
      setBusy(false);
    }
  }, []);

  // Arming asks first; disarming is immediate.
  const toggleArmed = useCallback(async () => {
    if (!status.armed) {
      askToArm();
      return;
    }
    await whileBusy(disarmLive);
  }, [askToArm, status.armed, whileBusy]);

  const killNow = useCallback(() => whileBusy(stopEverything), [whileBusy]);

  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.shiftKey && event.key.toLowerCase() === 'k') {
        // This chord means "stop everything" app-wide. Swallow it completely so the code
        // editor never also runs its own binding (Delete Line) on the same keypress.
        event.preventDefault();
        event.stopImmediatePropagation();
        void killNow();
      }
    };
    // Capture phase on window: the code editor handles Ctrl+Shift+K itself (Delete Line) and
    // stops the event, so a bubbling document listener would never see it there.
    window.addEventListener('keydown', handler, true);
    return () => window.removeEventListener('keydown', handler, true);
  }, [killNow]);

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
        onClick={() => void killNow()}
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
