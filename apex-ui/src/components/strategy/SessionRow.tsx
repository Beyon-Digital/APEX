import React from 'react';
import { Square } from 'lucide-react';
import { formatQuantity, formatTimestamp } from '../../lib/format';
import { isRunning } from '../../lib/strategyThread';
import type { StrategySessionInfoDto } from '../../lib/types';
import { useStrategyStore } from '../../stores/strategyStore';
import { ModeBadge } from '../run/RunBadges';
import { Button } from '../ui/button';

const STATES: Record<string, string> = { starting: 'Starting', running: 'Running', stopped: 'Stopped', error: 'Failed' };

interface Props {
  path: string;
  /** Absent for a session the app names but has no details of yet. */
  session?: StrategySessionInfoDto;
}

/** One strategy session: whether it reaches a real market, what it is doing, and the way to stop it. */
export const SessionRow: React.FC<Props> = ({ path, session }) => {
  const live = session ? session.broker_id !== 'paper' : false;
  const last = session?.recent_logs[session.recent_logs.length - 1];
  const active = session ? isRunning(session) : true;
  return (
    <li className="flex items-start justify-between gap-3 px-4 py-2" data-testid={`strategy-session-${path}`}>
      <div className="min-w-0 text-xs text-text-2">
        <p className="flex flex-wrap items-center gap-2 text-sm text-text">
          {session && <ModeBadge live={live} />}
          {live && <span className="font-medium">{session!.broker_id}</span>}
          <span className="min-w-0 break-all">{path}</span>
        </p>
        {session ? (
          <p className="tabular-nums">
            {STATES[session.state] ?? session.state}, {session.symbol} {session.timeframe}, {formatQuantity(session.quantity)} per order, {session.held ? 'holds a position' : 'flat'},
            {' '}{session.bars_processed} bars, {session.orders_placed} orders, started {formatTimestamp(session.started_at)}
            {session.strategy_version ? `, version ${session.strategy_version}` : ''}
          </p>
        ) : <p>Starting</p>}
        {last && <p className="truncate" title={last}>{last}</p>}
        {session?.last_error && <p className="break-words text-danger">Failed: {session.last_error}</p>}
      </div>
      {active && (
        <Button size="compact" variant="destructive" onClick={() => void useStrategyStore.getState().stop(path)} aria-label={`Stop ${path}`}>
          <Square size={16} strokeWidth={1.5} aria-hidden="true" />
          Stop
        </Button>
      )}
    </li>
  );
};
