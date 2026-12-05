import React from 'react';
import { formatTimestamp } from '../../lib/format';
import { codeOf } from '../../lib/strategyThread';
import type { StrategyEventDto } from '../../lib/types';
import { ModeBadge } from '../run/RunBadges';
import { Button } from '../ui/button';
import type { RecordState } from './useStrategyData';

const CODE = { current: 'the saved code', earlier: 'earlier code', unknown: 'code version not recorded' };
const ACTORS: Record<string, string> = { user: 'you', copilot: 'the Copilot', automation: 'an automation', system: 'APEX' };

/** Loading and failing, said once for every list read from a strategy's record. */
export const RecordProblem: React.FC<{ state: RecordState }> = ({ state }) => {
  if (state.error) {
    return (
      <div role="alert" className="flex flex-wrap items-center gap-2 text-sm text-danger">
        <span className="min-w-0 flex-1 break-words">Could not read the history: {state.error}</span>
        <Button size="compact" onClick={state.reload}>Try again</Button>
      </div>
    );
  }
  if (state.record) return null;
  return (
    <div aria-label="Reading the history" className="flex flex-col gap-2">
      {[0, 1, 2].map((i) => <span key={i} className="block h-4 rounded bg-surface-2" />)}
    </div>
  );
};

interface Props {
  title: string;
  state: RecordState;
  /** Which of the recorded events this list shows. */
  pick: (event: StrategyEventDto) => boolean;
  testId: string;
  empty: string;
  note: string;
}

/** What the activity log holds of one kind of thing a strategy has done, newest first. */
export const Recorded: React.FC<Props> = ({ title, state, pick, testId, empty, note }) => {
  const head = state.record?.versions[0];
  const events = state.record?.events.filter(pick) ?? [];
  return (
    <section className="flex flex-col gap-2">
      <h3 className="text-sm font-semibold">{title}</h3>
      <RecordProblem state={state} />
      {state.record && events.length === 0 && <p className="text-sm text-text-2">{empty}</p>}
      {events.length > 0 && (
        <ol className="divide-y divide-border">
          {events.map((event) => {
            const code = codeOf(event, head);
            const ran = event.ok && event.action !== 'strategy.stop';
            return (
              <li key={event.id} className="py-2 text-sm" data-testid={testId} data-code={code} data-mode={event.mode ?? undefined}>
                <p className="flex flex-wrap items-center gap-2">
                  {event.mode && <ModeBadge live={event.mode === 'live'} />}
                  <span className={event.ok ? 'min-w-0 break-words' : 'min-w-0 break-words text-danger'}>{!event.ok && 'Failed: '}{event.summary}</span>
                </p>
                {!event.ok && event.details && <p className="break-words text-text-2">{event.details}</p>}
                <p className="text-xs tabular-nums text-text-3">
                  {formatTimestamp(event.ts)} by {ACTORS[event.actor] ?? event.actor}
                  {ran && event.version !== null && `, version ${event.version}`}
                  {ran && `, ${CODE[code]}`}
                </p>
              </li>
            );
          })}
        </ol>
      )}
      <p className="max-w-reading text-xs text-text-3">{note}{state.record?.truncated ? ' Only the newest entries are shown.' : ''}</p>
    </section>
  );
};
