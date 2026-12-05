// Strategy sessions of the browser mock. Reached only through `invoke` after its production guard,
// so none of this is in a release build.
import { recordMockActivity } from './mockMl';
import { strategyId } from './strategyNames';
import type { StrategySessionInfoDto } from './types';

let sessions: StrategySessionInfoDto[] = [];

export const setMockSessions = (next: StrategySessionInfoDto[]) => { sessions = next.map((s) => ({ ...s })); };

const isRunning = (s: StrategySessionInfoDto) => s.state === 'running' || s.state === 'starting';
/** The running session of a strategy, however its path was spelled. */
export const mockRunningSession = (id: string) => sessions.find((s) => isRunning(s) && strategyId(s.path) === id);

/** As the desktop app stops a session: it closes what it holds, unless a live account may not trade. */
function stop(path: string, mayTradeLive: boolean) {
  const session = sessions.find((s) => s.path === path);
  if (!session || (session.state !== 'running' && session.state !== 'starting')) return;
  const live = session.broker_id !== 'paper';
  const lines = [...session.recent_logs];
  let held = session.held;
  if (held && (!live || mayTradeLive)) {
    held = false;
    lines.push(`${live ? 'LIVE' : 'PAPER'} position closed by stop`);
  } else if (held) {
    lines.push(`Strategy stopped; the ${session.broker_id} position in ${session.symbol} was NOT closed. Close it manually.`);
  }
  lines.push('Strategy stopped; worker terminated');
  Object.assign(session, { state: 'stopped', held, recent_logs: lines });
  recordMockActivity('user', 'strategy.stop', 'strategy', path, `Stopped ${path} (${session.symbol} on ${session.broker_id}, ${session.orders_placed} orders)`, true, null, true);
}

/** Answers the session commands; `undefined` for anything else. */
export function handleRunMock(cmd: string, args: Record<string, unknown> | undefined, mayTradeLive: boolean): { value: unknown } | undefined {
  if (cmd === 'list_strategy_session_details') return { value: sessions.map((s) => ({ ...s, recent_logs: [...s.recent_logs] })) };
  if (cmd === 'list_strategy_sessions') return { value: sessions.filter((s) => s.state === 'running' || s.state === 'starting').map((s) => s.path) };
  if (cmd === 'stop_strategy_file') {
    stop(String(args?.path), mayTradeLive);
    return { value: undefined };
  }
  return undefined;
}
