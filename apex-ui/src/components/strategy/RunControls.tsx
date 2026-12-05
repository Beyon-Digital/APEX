import React, { useEffect, useMemo, useState } from 'react';
import { useBrokerStore } from '../../stores/brokerStore';
import { useStrategyStore } from '../../stores/strategyStore';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { Select } from '../ui/select';

/** How long a first click on a live run waits for the second. */
const CONFIRM_MS = 6000;

const field = 'flex items-center gap-2 text-sm text-text-2';

/** Account, size and length of a run, and the buttons that start and stop one. */
export const RunControls: React.FC<{ path: string; running: boolean; sessionKey: string | null }> = ({ path, running, sessionKey }) => {
  const runBroker = useStrategyStore((s) => s.runBroker);
  const runQuantity = useStrategyStore((s) => s.runQuantity);
  const runMinutes = useStrategyStore((s) => s.runMinutes);
  const starting = useStrategyStore((s) => s.runs[path] === 'running');
  const setRun = useStrategyStore((s) => s.setRun);
  const connections = useBrokerStore((s) => s.connections);
  const runnable = useMemo(() => connections.filter((b) => b.mode === 'paper' || (b.execution_available && b.authenticated)), [connections]);
  const broker = runnable.find((b) => b.broker_id === runBroker);
  const live = runBroker !== 'paper';
  const brokerName = broker?.display_name ?? runBroker;

  useEffect(() => {
    if (runBroker !== 'paper' && !runnable.some((b) => b.broker_id === runBroker)) setRun({ runBroker: 'paper' });
  }, [runBroker, runnable, setRun]);

  // A live run needs a second click; it disarms itself so a stray click cannot start it later.
  // The second click confirms what the first showed: change anything and it starts over.
  const shown = JSON.stringify([path, runBroker, runQuantity, runMinutes]);
  const [asked, setAsked] = useState<string | null>(null);
  const confirming = asked === shown;
  useEffect(() => {
    if (asked === null) return;
    const timer = setTimeout(() => setAsked(null), CONFIRM_MS);
    return () => clearTimeout(timer);
  }, [asked]);

  const start = (event: React.MouseEvent) => {
    if (live && !confirming) {
      setAsked(shown);
      return;
    }
    // The second click of a double click is not a second decision.
    if (live && event.detail > 1) return;
    setAsked(null);
    void useStrategyStore.getState().run(path);
  };

  return (
    <div className="flex shrink-0 flex-wrap items-center gap-3 border-b border-border px-4 py-2">
      <label className={field}>
        Account
        <Select size="compact" className="w-44" value={runBroker} onChange={(e) => { setRun({ runBroker: e.target.value }); setAsked(null); }} data-testid="strategy-run-broker">
          {runnable.map((b) => <option key={b.broker_id} value={b.broker_id}>{b.mode === 'paper' ? 'Paper (simulated)' : `LIVE ${b.display_name}`}</option>)}
          {runnable.length === 0 && <option value="paper">Paper (simulated)</option>}
        </Select>
      </label>
      <label className={field}>
        Size
        <Input size="compact" type="number" min="0" step="any" className="w-20 tabular-nums" value={runQuantity} onChange={(e) => setRun({ runQuantity: Number(e.target.value) })} data-testid="paper-strategy-quantity" />
      </label>
      <label className={field} title="The session stops itself after this long (1 to 1440)">
        Minutes
        <Input size="compact" type="number" min="1" max="1440" step="1" className="w-20 tabular-nums" value={runMinutes} onChange={(e) => setRun({ runMinutes: Math.max(1, Math.min(1440, Math.round(Number(e.target.value) || 30))) })} data-testid="strategy-run-minutes" />
      </label>
      <Button
        size="compact"
        variant={!live ? 'primary' : confirming ? 'danger' : 'destructive'}
        onClick={start}
        disabled={!Number.isFinite(runQuantity) || runQuantity <= 0 || running || starting}
        title={live ? `Places real orders on ${brokerName}. Live trading must be armed; the order and daily caps apply.` : undefined}
        data-testid="execute-strategy"
      >
        {!live ? 'Run paper' : confirming ? `Confirm: trade LIVE on ${brokerName}` : `Run LIVE on ${brokerName}`}
      </Button>
      <Button size="compact" onClick={() => { if (sessionKey) void useStrategyStore.getState().stop(sessionKey); }} disabled={!sessionKey} data-testid="strategy-stop">
        Stop
      </Button>
    </div>
  );
};
