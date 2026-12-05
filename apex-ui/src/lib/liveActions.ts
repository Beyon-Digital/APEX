import { getLiveStatus, getRiskStatus, killSwitch, setLiveArmed } from './tauri';
import { useLiveStore } from '../stores/liveStore';
import { useNotificationStore } from '../stores/notificationStore';
import { useRiskStore } from '../stores/riskStore';

const message = (err: unknown) => (err instanceof Error ? err.message : String(err));

/** Read the live safeguards now rather than at the next poll. A failed read changes nothing. */
export async function refreshLiveStatus(): Promise<void> {
  try {
    const status = await getLiveStatus();
    if (typeof status?.armed === 'boolean') useLiveStore.getState().setStatus(status);
  } catch {
    // the poll tries again
  }
}

/** Disarming never asks: it only makes things safer. */
export async function disarmLive(): Promise<void> {
  try {
    useLiveStore.getState().setStatus(await setLiveArmed(false));
  } catch (err) {
    useNotificationStore.getState().notify({ title: 'Could not disarm', detail: message(err), tone: 'danger' });
  }
}

/** The kill switch: halt trading and cancel working live orders, and say what happened. */
export async function stopEverything(): Promise<void> {
  const { notify } = useNotificationStore.getState();
  try {
    const result = await killSwitch();
    useLiveStore.getState().setStatus({ ...useLiveStore.getState().status, armed: false, halted: true });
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
    notify({ title: 'Kill switch failed', detail: message(err), tone: 'danger' });
  }
}
