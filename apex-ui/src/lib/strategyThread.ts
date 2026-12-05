// Where a strategy has got to: draft, backtested, paper, live. Every word comes from something the
// backend records: the ledger's versions, the activity log, and the sessions running now. Nothing
// here says a strategy has passed anything or been promoted, because nothing records that.
import { formatTimestamp } from './format';
import { strategyId } from './strategyNames';
import type { StrategyEventDto, StrategyRecordDto, StrategySessionInfoDto, VersionDto } from './types';

export type StageId = 'draft' | 'backtested' | 'paper' | 'live';
/** `unknown`: the record could not be read, which is not the same as nothing recorded. */
export type StageStatus = 'recorded' | 'running' | 'none' | 'unknown';

export interface Stage {
  id: StageId;
  label: string;
  status: StageStatus;
  text: string;
}

/** Whether what ran is the code of the newest version, going by content hash. */
export function codeOf(event: StrategyEventDto, head: VersionDto | undefined): 'current' | 'earlier' | 'unknown' {
  if (!event.hash || !head?.content_hash) return 'unknown';
  return event.hash === head.content_hash ? 'current' : 'earlier';
}

function tally(events: StrategyEventDto[], head: VersionDto | undefined, truncated: boolean): string {
  const codes = events.map((event) => codeOf(event, head));
  // Compared with the saved code: edits still in the editor have not run.
  const words = codes.includes('current') ? 'including the saved code'
    : codes.includes('earlier') ? 'none on the saved code'
      : 'code version not recorded';
  return `${truncated ? 'At least ' : ''}${events.length} recorded, ${words}`;
}

export const isRunning = (session: StrategySessionInfoDto) => session.state === 'running' || session.state === 'starting';

interface Input {
  path: string;
  /** `null` while it is being read, or when it could not be. */
  record: StrategyRecordDto | null;
  sessions: StrategySessionInfoDto[];
  dirty: boolean;
}

export function buildThread({ path, record, sessions, dirty }: Input): Stage[] {
  const head = record?.versions[0];
  const id = strategyId(path);
  const unsaved = dirty ? ', unsaved edits' : '';

  const draft: Stage = !record
    ? { id: 'draft', label: 'Draft', status: 'unknown', text: `History not read${unsaved}` }
    : head
      ? { id: 'draft', label: 'Draft', status: 'recorded', text: `Version ${head.version}, saved ${formatTimestamp(head.ts)}${unsaved}` }
      : { id: 'draft', label: 'Draft', status: 'none', text: `No saved version is recorded${unsaved}` };

  const backtests = record?.events.filter((e) => e.action === 'strategy.backtest') ?? [];
  const passed = backtests.filter((e) => e.ok);
  const backtested: Stage = !record
    ? { id: 'backtested', label: 'Backtested', status: 'unknown', text: 'History not read' }
    : passed.length > 0
      ? { id: 'backtested', label: 'Backtested', status: 'recorded', text: tally(passed, head, record.truncated) }
      : { id: 'backtested', label: 'Backtested', status: 'none', text: backtests.length > 0 ? 'No successful backtest recorded' : 'No backtest recorded' };

  const run = (mode: 'paper' | 'live', label: string): Stage => {
    const now = sessions.find((s) => strategyId(s.path) === id && isRunning(s) && (s.broker_id === 'paper') === (mode === 'paper'));
    if (now) return { id: mode, label, status: 'running', text: mode === 'live' ? `Running now on ${now.broker_id}` : 'Running now' };
    if (!record) return { id: mode, label, status: 'unknown', text: 'History not read' };
    // A start is recorded once a session is running; one that could not start does not count.
    const starts = record.events.filter((e) => e.action === 'strategy.start' && e.ok && e.mode === mode);
    return starts.length > 0
      ? { id: mode, label, status: 'recorded', text: tally(starts, head, record.truncated) }
      : { id: mode, label, status: 'none', text: `No ${mode} run recorded` };
  };

  return [draft, backtested, run('paper', 'Paper'), run('live', 'Live')];
}
