import React, { useEffect, useMemo, useState } from 'react';
import { Activity, CircleAlert, CircleCheck, Play, Radio } from 'lucide-react';
import { getRiskStatus, listAutomations, listStrategySessionDetails, resetHalt } from '../../lib/tauri';
import { formatPrice } from '../../lib/format';
import { cn } from '../../lib/cn';
import { useArtifactStore } from '../../stores/artifactStore';
import { useBrokerStore } from '../../stores/brokerStore';
import { useMarketStore } from '../../stores/marketStore';
import { useRiskStore } from '../../stores/riskStore';
import { useWorkspaceStore } from '../../stores/workspaceStore';
import { ConfirmDialog } from '../app/ConfirmDialog';
import { NotificationCentre } from '../app/NotificationCentre';
import { PnlValue } from '../common/PnlValue';
import { LiveControls } from '../trading/LiveControls';
import { Button } from '../ui/button';

const FEED_STALE_MS = 15_000;
const RUNNING_POLL_MS = 5_000;

function useNow(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

/** Strategy sessions running plus automations switched on. `null` until first read. */
function useRunningCount(): number | null {
  const [count, setCount] = useState<number | null>(null);
  const changes = useArtifactStore((s) => s.activityVersion);
  useEffect(() => {
    let stale = false;
    const read = async () => {
      try {
        const [sessions, automations] = await Promise.all([listStrategySessionDetails(), listAutomations()]);
        if (stale) return;
        const running = (Array.isArray(sessions) ? sessions : []).filter((s) => s.state === 'running' || s.state === 'starting').length;
        const enabled = (Array.isArray(automations) ? automations : []).filter((a) => a.enabled).length;
        setCount(running + enabled);
      } catch {
        // keep the last figure; the next read tries again
      }
    };
    void read();
    const timer = setInterval(() => void read(), RUNNING_POLL_MS);
    return () => { stale = true; clearInterval(timer); };
  }, [changes]);
  return count;
}

const RiskState: React.FC = () => {
  const risk = useRiskStore((s) => s.status);
  const setRisk = useRiskStore((s) => s.setStatus);
  const [asking, setAsking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const reset = async () => {
    try {
      await resetHalt();
      setRisk(await getRiskStatus());
      setError(null);
      setAsking(false);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  // Show a halt as soon as anything reports it, without waiting for the next poll.
  const changes = useArtifactStore((s) => s.activityVersion);
  useEffect(() => {
    if (changes === 0) return;
    void getRiskStatus().then((next) => { if (typeof next?.session_pnl === 'number') setRisk(next); }).catch(() => undefined);
  }, [changes, setRisk]);

  return (
    <div className="flex min-w-0 items-center gap-2">
      <span className={cn('flex min-w-0 items-center gap-1', risk.is_halted ? 'font-medium text-danger' : 'text-text-2')} data-testid="risk-state" role="status">
        {risk.is_halted ? <CircleAlert size={16} strokeWidth={1.5} aria-hidden="true" /> : <CircleCheck size={16} strokeWidth={1.5} aria-hidden="true" />}
        <span className="max-w-[18rem] truncate" title={risk.halt_reason ?? undefined}>
          {!risk.is_halted ? 'Risk OK' : !risk.halt_reason ? 'Halted' : risk.halt_reason.startsWith('Halted') ? risk.halt_reason : `Halted: ${risk.halt_reason}`}
        </span>
      </span>
      {risk.is_halted && <Button size="compact" onClick={() => setAsking(true)} data-testid="risk-reset">Reset</Button>}
      <ConfirmDialog
        open={asking}
        onOpenChange={(open) => { setAsking(open); if (!open) setError(null); }}
        title="Reset the trading halt?"
        description={
          <>
            <p>This sets today&rsquo;s realised P&amp;L ({formatPrice(risk.session_pnl)}) back to zero and allows orders again.</p>
            {risk.halt_reason && <p className="mt-2">Halted because: {risk.halt_reason}</p>}
          </>
        }
        confirmLabel="Reset halt"
        dangerous
        error={error}
        onConfirm={() => void reset()}
      />
    </div>
  );
};

/** Always on screen: what you are trading, whether it is safe, and whether the data is current. */
export const StatusStrip: React.FC = () => {
  const activeBrokerId = useBrokerStore((s) => s.activeBrokerId);
  const connections = useBrokerStore((s) => s.connections);
  const broker = useMemo(() => connections.find((c) => c.broker_id === activeBrokerId), [activeBrokerId, connections]);
  const live = broker?.mode === 'live';
  const risk = useRiskStore((s) => s.status);
  // To the second: the strip does not need to redraw for every quote.
  const lastQuoteAt = useMarketStore((s) => (s.lastQuoteAt === null ? null : Math.floor(s.lastQuoteAt / 1000) * 1000));
  const symbols = useMarketStore((s) => s.quotes.size);
  const setCommandTab = useWorkspaceStore((s) => s.setCommandTab);
  const running = useRunningCount();
  const now = useNow();
  const age = lastQuoteAt === null ? null : Math.max(0, Math.round((now - lastQuoteAt) / 1000));
  const fresh = age !== null && age * 1000 < FEED_STALE_MS;

  return (
    <header className="flex h-12 shrink-0 items-center gap-4 overflow-hidden border-b border-border bg-surface px-4 text-xs text-text-2" data-testid="status-strip" aria-label="Trading status">
      <span
        data-testid="trading-mode"
        data-mode={live ? 'live' : 'paper'}
        className={cn('flex h-8 shrink-0 items-center rounded border px-3 text-sm font-semibold', live ? 'border-danger text-danger' : 'border-border-strong text-text')}
      >
        {live ? `Live · ${broker?.display_name}` : 'Paper'}
      </span>
      <LiveControls />
      <RiskState />
      {/* A halt needs the room for its reason, so the figures give way on narrower windows. */}
      <span className={cn('hidden shrink-0 items-center gap-1', risk.is_halted ? '2xl:flex' : 'lg:flex')}>
        <span className="text-text-3">Session P&L:</span>
        <PnlValue value={risk.session_pnl} className="text-xs" />
      </span>
      <span className={cn('hidden shrink-0 text-text-3', risk.is_halted ? '2xl:inline' : 'xl:inline')}>Max Loss: {formatPrice(risk.max_daily_loss)}</span>
      <div className="ml-auto flex shrink-0 items-center gap-3">
        <span className="flex items-center gap-1" data-testid="feed-status" title={`${symbols} symbols streaming`}>
          <Radio size={16} strokeWidth={1.5} aria-hidden="true" className={fresh ? 'text-success' : 'text-text-3'} />
          {age === null ? 'No data yet' : fresh ? `Data live · ${age}s` : `Data stale · ${age}s`}
        </span>
        <Button size="compact" variant="ghost" onClick={() => setCommandTab('automations')} data-testid="running-count" title="Strategy sessions running and automations switched on">
          {running ? <Play size={16} strokeWidth={1.5} aria-hidden="true" /> : <Activity size={16} strokeWidth={1.5} aria-hidden="true" />}
          {running === null ? '…' : `${running} running`}
        </Button>
        <NotificationCentre />
        <time className="hidden font-mono tabular-nums text-text-3 md:inline" dateTime={new Date(now).toISOString()}>
          {new Date(now).toLocaleTimeString(undefined, { timeZoneName: 'short' })}
        </time>
      </div>
    </header>
  );
};
