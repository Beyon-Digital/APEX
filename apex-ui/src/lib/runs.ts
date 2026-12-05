// What the Run area shows: strategy sessions and automations read as one kind of thing.
import { positionState, type PositionState } from '../components/monitor/positionState';
import type { BrokerAccess } from './brokerAccess';
import { sideLabel } from './orders';
import type { AutomationDto, PositionDto, StrategySessionInfoDto } from './types';

export interface RunContext {
  /** Live trading is armed. */
  armed: boolean;
  /** The risk engine refuses new orders. */
  halted: boolean;
  now: number;
  /** When rules were last switched on from this window, so a long-off rule is not at once "overdue". */
  switchedOnAt?: Record<string, number>;
}

/** `bad` is broken, `attention` is on but not doing what it looks like it does. */
export type RunTone = 'ok' | 'attention' | 'bad' | 'off';

export interface RunState {
  code: string;
  label: string;
  tone: RunTone;
}

const state = (code: string, label: string, tone: RunTone): RunState => ({ code, label, tone });

export const isActiveSession = (session: StrategySessionInfoDto) => session.state === 'running' || session.state === 'starting';

export function sessionState(session: StrategySessionInfoDto, access: BrokerAccess, ctx: RunContext, stopping: boolean): RunState {
  if (isActiveSession(session)) {
    if (stopping) return state('stopping', 'Stopping', 'attention');
    if (session.state === 'starting') return state('starting', 'Starting', 'ok');
    if (ctx.halted) return state('running-halted', 'Running, trading halted', 'attention');
    if (access.live && !ctx.armed) return state('running-disarmed', 'Running, live disarmed', 'attention');
    return state('running', 'Running', 'ok');
  }
  const failed = session.state === 'error';
  const word = failed ? 'Failed' : 'Stopped';
  if (session.held) return state(failed ? 'failed-held' : 'stopped-held', `${word}, position left open`, failed ? 'bad' : 'attention');
  return state(failed ? 'failed' : 'stopped', word, failed ? 'bad' : 'off');
}

/** A rule that has missed this many runs is overdue. */
const MISSED_RUNS = 3;
const OVERDUE_FLOOR_SECS = 60;

function isOverdue(rule: AutomationDto, ctx: RunContext): boolean {
  const since = Math.max(Date.parse(rule.last_run_at ?? rule.created_at) || 0, ctx.switchedOnAt?.[rule.id] ?? 0);
  const allowed = Math.max(rule.interval_secs * MISSED_RUNS, rule.interval_secs + OVERDUE_FLOOR_SECS);
  return since > 0 && ctx.now - since > allowed * 1000;
}

export function automationState(rule: AutomationDto, access: BrokerAccess, ctx: RunContext): RunState {
  if (!rule.enabled) return state('off', 'Off', 'off');
  if (access.live) {
    if (!access.adapter) return state('on-unchecked', 'On, broker not checked', 'attention');
    if (access.blocked) return state('on-blocked', 'On, orders blocked', 'attention');
    if (access.connection && !access.connection.authenticated) return state('on-disconnected', 'On, broker not connected', 'attention');
  }
  if (ctx.halted) return state('on-halted', 'On, trading halted', 'attention');
  if (access.live && !ctx.armed) return state('on-disarmed', 'On, live disarmed', 'attention');
  // As the scheduler words the outcome of a run.
  const result = rule.last_result ?? '';
  if (result.startsWith('blocked:')) return state('on-run-blocked', 'On, last run blocked', 'attention');
  if (result.startsWith('order rejected')) return state('on-rejected', 'On, last order rejected', 'bad');
  if (result.startsWith('signal error')) return state('on-signal-error', 'On, signal error', 'bad');
  if (isOverdue(rule, ctx)) return state('on-overdue', 'On, overdue', 'attention');
  return state('on', 'On', 'ok');
}

export interface RunPosition {
  state: PositionState | 'unknown';
  /** Net size, without its sign. */
  quantity: number;
  pnl: number | null;
}

const signed = (p: PositionDto) => (p.quantity < 0 || sideLabel(p.side) === 'Sell' ? -Math.abs(p.quantity) : Math.abs(p.quantity));

/** The account's position in a symbol at a broker. `unknown` when the app does not read it. */
export function runPosition(brokerId: string, symbol: string, positions: PositionDto[], activeBrokerId: string, read: boolean): RunPosition {
  const found = read ? positionState({ broker_id: brokerId, symbol }, positions, activeBrokerId) : null;
  if (found === null) return { state: 'unknown', quantity: 0, pnl: null };
  const rows = positions.filter((p) => p.symbol.toUpperCase() === symbol.toUpperCase() && (!p.broker_id || p.broker_id === brokerId) && p.quantity !== 0);
  return {
    state: found,
    quantity: Math.abs(rows.reduce((total, p) => total + signed(p), 0)),
    pnl: rows.length > 0 ? rows.reduce((total, p) => total + p.pnl, 0) : null,
  };
}

export interface RunRow {
  key: string;
  name: string;
  kind: 'Strategy' | 'Automation';
  symbol: string;
  brokerId: string;
  brokerName: string;
  live: boolean;
  /** A session that is running, or a rule that is switched on. */
  active: boolean;
  state: RunState;
  position: RunPosition;
  /** Another active run trades the same symbol at the same broker. */
  shared: boolean;
  lastAction: string;
  lastAt: string | null;
  session?: StrategySessionInfoDto;
  rule?: AutomationDto;
}

export const sessionName = (path: string) => path.split('/').pop() || path;

interface Sources {
  sessions: StrategySessionInfoDto[];
  rules: AutomationDto[];
  positions: PositionDto[];
  positionsRead: boolean;
  activeBrokerId: string;
  access: (brokerId: string) => BrokerAccess;
  ctx: RunContext;
  stopping: ReadonlySet<string>;
}

export function buildRuns({ sessions, rules, positions, positionsRead, activeBrokerId, access, ctx, stopping }: Sources): RunRow[] {
  const place = (brokerId: string, symbol: string) => {
    const broker = access(brokerId);
    return {
      symbol, brokerId, brokerName: broker.name, live: broker.live, shared: false,
      position: runPosition(brokerId, symbol, positions, activeBrokerId, positionsRead),
    };
  };
  const rows: RunRow[] = [
    ...sessions.map((session): RunRow => ({
      ...place(session.broker_id, session.symbol),
      key: `session:${session.path}`,
      name: sessionName(session.path),
      kind: 'Strategy',
      active: isActiveSession(session),
      state: sessionState(session, access(session.broker_id), ctx, stopping.has(session.path)),
      lastAction: (session.state === 'error' && session.last_error) || session.recent_logs[session.recent_logs.length - 1] || 'Nothing logged yet',
      lastAt: null,
      session,
    })),
    ...rules.map((rule): RunRow => ({
      ...place(rule.broker_id, rule.symbol),
      key: `automation:${rule.id}`,
      name: rule.name,
      kind: 'Automation',
      active: rule.enabled,
      state: automationState(rule, access(rule.broker_id), ctx),
      lastAction: rule.last_result ?? (rule.last_run_at ? 'Ran' : 'Has not run yet'),
      lastAt: rule.last_run_at,
      rule,
    })),
  ];
  const holders = new Map<string, number>();
  const where = (row: RunRow) => `${row.brokerId}|${row.symbol.toUpperCase()}`;
  rows.filter((r) => r.active).forEach((r) => holders.set(where(r), (holders.get(where(r)) ?? 0) + 1));
  return rows.map((row) => ({ ...row, shared: (holders.get(where(row)) ?? 0) > (row.active ? 1 : 0) }));
}

export const positionText = (row: Pick<RunRow, 'position' | 'shared'>, quantity: (value: number) => string) => {
  const { state: held, quantity: size } = row.position;
  if (held === 'unknown') return 'Unknown';
  if (held === 'flat') return 'Flat';
  return `${held === 'long' ? 'Long' : 'Short'} ${quantity(size)}${row.shared ? ', shared' : ''}`;
};

export function formatInterval(secs: number): string {
  if (secs % 3600 === 0) return `${secs / 3600}h`;
  if (secs % 60 === 0) return `${secs / 60}m`;
  return `${secs}s`;
}
