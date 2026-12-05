import React, { useEffect, useState } from 'react';
import { formatPrice } from '../../lib/format';
import { refreshLiveStatus } from '../../lib/liveActions';
import { getRiskStatus, resetHalt } from '../../lib/tauri';
import { useLiveStore } from '../../stores/liveStore';
import { useRiskStore } from '../../stores/riskStore';
import { ConfirmDialog } from '../app/ConfirmDialog';

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** The halt was reset. */
  onReset?: () => void;
}

/** The one question asked before a trading halt is cleared, wherever it is asked from. */
export const ResetHaltDialog: React.FC<Props> = ({ open, onOpenChange, onReset }) => {
  const risk = useRiskStore((s) => s.status);
  const setRisk = useRiskStore((s) => s.setStatus);
  const armed = useLiveStore((s) => s.status.armed);
  const armedKnown = useLiveStore((s) => s.known);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // What follows from resetting depends on whether live trading is armed: read it as the question opens.
  useEffect(() => { if (open) void refreshLiveStatus(); }, [open]);

  const reset = async () => {
    setBusy(true);
    try {
      await resetHalt();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setBusy(false);
      return;
    }
    // The halt is cleared; reading the result back may fail without undoing that.
    try {
      setRisk(await getRiskStatus());
    } catch {
      // the next poll reads it
    }
    void refreshLiveStatus();
    setError(null);
    setBusy(false);
    onOpenChange(false);
    onReset?.();
  };

  return (
    <ConfirmDialog
      open={open}
      onOpenChange={(next) => { if (!next) setError(null); onOpenChange(next); }}
      title="Reset the trading halt?"
      description={
        <>
          <p>This sets today&rsquo;s realised P&amp;L ({formatPrice(risk.session_pnl)}) back to zero and allows orders again. Automations paused by the kill switch resume.</p>
          <p className="mt-2">
            {!armedKnown ? 'APEX has not read whether live trading is armed.'
              : armed ? 'Live trading is armed, so live orders can go out again as soon as you reset.'
                : 'Live trading stays off until you arm it.'}
          </p>
          {risk.halt_reason && <p className="mt-2">Halted because: {risk.halt_reason}</p>}
        </>
      }
      confirmLabel="Reset halt"
      dangerous
      busy={busy}
      confirmDisabled={!risk.is_halted}
      error={error}
      onConfirm={() => void reset()}
    />
  );
};
