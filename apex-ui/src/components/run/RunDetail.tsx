import React, { useCallback, useEffect, useState } from 'react';
import { formatQuantity, formatTimestamp } from '../../lib/format';
import { formatInterval, positionText, type RunRow } from '../../lib/runs';
import { listActivity } from '../../lib/tauri';
import type { ActivityDto } from '../../lib/types';
import { useArtifactStore } from '../../stores/artifactStore';
import { Modal } from '../app/Modal';
import { Button } from '../ui/button';
import { ModeBadge, StateText } from './RunBadges';

const POLL_MS = 3000;
const ACTIVITY_LIMIT = 100;

/** What the activity log holds about one strategy or rule. */
function useRecorded(kind: 'strategy' | 'automation', targetId: string) {
  const [entries, setEntries] = useState<ActivityDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const changes = useArtifactStore((s) => s.activityVersion);
  const load = useCallback(async () => {
    try {
      const next = await listActivity({ kind, targetId, limit: ACTIVITY_LIMIT });
      if (!Array.isArray(next)) throw new Error('The app did not list activity.');
      setEntries(next);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, [kind, targetId]);
  useEffect(() => { void load(); }, [load, changes]);
  useEffect(() => {
    const timer = setInterval(() => void load(), POLL_MS);
    return () => clearInterval(timer);
  }, [load]);
  return { entries, error, load };
}

const Fact: React.FC<{ label: string; children: React.ReactNode }> = ({ label, children }) => (
  <div className="min-w-0">
    <dt className="text-xs text-text-3">{label}</dt>
    <dd className="break-words text-sm tabular-nums">{children}</dd>
  </div>
);

const count = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`;

const Recorded: React.FC<{ kind: 'strategy' | 'automation'; targetId: string }> = ({ kind, targetId }) => {
  const { entries, error, load } = useRecorded(kind, targetId);
  return (
    <section className="mt-8">
      <h3 className="text-sm font-semibold">Recorded activity</h3>
      {error && (
        <div role="alert" className="mt-2 flex flex-wrap items-center gap-2 text-sm text-danger">
          <span className="min-w-0 flex-1 break-words">Could not read the activity log: {error}</span>
          <Button size="compact" onClick={() => void load()}>Try again</Button>
        </div>
      )}
      {entries === null && !error && (
        <div aria-label="Loading activity" className="mt-2 flex flex-col gap-2">
          {[0, 1, 2].map((i) => <span key={i} className="block h-4 rounded bg-surface-2" />)}
        </div>
      )}
      {entries?.length === 0 && !error && <p className="mt-2 text-sm text-text-2">Nothing has been recorded about this run yet.</p>}
      {entries && entries.length > 0 && (
        <ol className="mt-2 divide-y divide-border">
          {entries.map((entry) => (
            <li key={entry.id} className="py-2 text-sm" data-testid="run-activity-item">
              <p className={entry.ok ? 'break-words' : 'break-words text-danger'}>{!entry.ok && 'Failed: '}{entry.summary}</p>
              {!entry.ok && entry.details && <p className="break-words text-text-2">{entry.details}</p>}
              <p className="text-xs text-text-3">{formatTimestamp(entry.ts)} by {entry.actor}</p>
            </li>
          ))}
        </ol>
      )}
    </section>
  );
};

/** One run's facts and logs, beside the grid. */
export const RunDetail: React.FC<{ row: RunRow; onClose: () => void }> = ({ row, onClose }) => {
  const { session, rule } = row;
  return (
    <Modal side title={row.name} onClose={onClose} testId="run-detail">
      <div className="flex flex-wrap items-center gap-3 text-sm">
        <ModeBadge live={row.live} />
        <StateText state={row.state} />
      </div>
      <dl className="mt-4 grid grid-cols-2 gap-3">
        <Fact label="What it is">{row.kind} on {row.symbol}</Fact>
        <Fact label="Broker">{row.brokerName}</Fact>
        <Fact label="Quantity">{formatQuantity((session ?? rule)!.quantity)}</Fact>
        <Fact label="Position at the broker">{positionText(row, formatQuantity)}</Fact>
        {session && (
          <>
            <Fact label="Started">{formatTimestamp(session.started_at)}</Fact>
            <Fact label="Bars processed">{count(session.bars_processed, 'bar')} of {session.timeframe}</Fact>
            <Fact label="Orders placed">{session.orders_placed}</Fact>
            <Fact label="Strategy version">{session.strategy_version ? `v${session.strategy_version}` : 'Not recorded'}</Fact>
          </>
        )}
        {rule && (
          <>
            <Fact label="Runs every">{formatInterval(rule.interval_secs)}</Fact>
            <Fact label="Model">{rule.model_id}</Fact>
            <Fact label="Orders today">{rule.orders_today}</Fact>
            <Fact label="Last run">{rule.last_run_at ? formatTimestamp(rule.last_run_at) : 'Has not run yet'}</Fact>
          </>
        )}
      </dl>
      {session && (
        <section className="mt-8">
          <h3 className="text-sm font-semibold">Output</h3>
          {session.last_error && <p className="mt-2 break-words text-sm text-danger">Failed: {session.last_error}</p>}
          {session.recent_logs.length === 0 ? <p className="mt-2 text-sm text-text-2">The session has not logged anything yet.</p> : (
            <>
              <p className="mt-1 text-xs text-text-3">Oldest first. Only the newest 60 lines are kept, and they carry no time.</p>
              <ol className="mt-2 max-h-64 overflow-y-auto rounded border border-border p-3 font-mono text-xs" tabIndex={0} aria-label="Session output">
                {session.recent_logs.map((line, index) => <li key={index} className="break-words" data-testid="run-log-line">{line}</li>)}
              </ol>
            </>
          )}
        </section>
      )}
      {rule && (
        <section className="mt-8">
          <h3 className="text-sm font-semibold">Last result</h3>
          <p className="mt-2 break-words text-sm text-text-2">{rule.last_result ?? 'Has not run yet.'}</p>
        </section>
      )}
      <Recorded kind={session ? 'strategy' : 'automation'} targetId={session ? session.path : rule!.id} />
    </Modal>
  );
};
