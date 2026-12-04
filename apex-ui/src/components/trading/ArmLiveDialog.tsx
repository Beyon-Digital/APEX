import React, { useState } from 'react';
import { setLiveArmed } from '../../lib/tauri';
import { useArmStore } from '../../stores/armStore';
import { useLiveStore } from '../../stores/liveStore';
import { ConfirmDialog } from '../app/ConfirmDialog';

export const ArmLiveDialog: React.FC = () => {
  const { asking, close } = useArmStore();
  const status = useLiveStore((s) => s.status);
  const setStatus = useLiveStore((s) => s.setStatus);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const arm = async () => {
    setBusy(true);
    try {
      setStatus(await setLiveArmed(true));
      setError(null);
      close();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <ConfirmDialog
      open={asking}
      onOpenChange={(open) => { if (!open) { setError(null); close(); } }}
      title="Arm live trading?"
      description={
        <>
          <p>Orders you, your strategies and your automations send to a live broker will reach the real market.</p>
          <p className="mt-2">Limits: {status.max_qty_per_order || '—'} units per order, {status.max_orders_per_day || '—'} orders a day ({status.orders_today} used today). Trading disarms when APEX restarts.</p>
        </>
      }
      confirmLabel="Arm live trading"
      dangerous
      busy={busy}
      error={error}
      onConfirm={() => void arm()}
    />
  );
};
