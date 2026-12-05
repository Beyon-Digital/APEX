// Strategy files of the browser mock, under the rules the desktop app enforces
// (apex-tauri/src/commands/strategy.rs and strategy_manage.rs). Reached only through `invoke` after
// its production guard, so none of this is in a release build.
import { ledgerContent, ledgerHead, ledgerHistoryOf, ledgerPut, ledgerRestoreVersion, ledgerTombstone, registerLedgerApplier } from './mockLedger';
import { mockActivity, recordMockActivity } from './mockMl';
import { mockRunningSession } from './mockRun';
import { strategyFileName, strategyId, strategyNameError } from './strategyNames';
import type {
  ActivityActor, BacktestMetricsDto, BacktestOpenPositionDto, BacktestSimulationDto, StrategyBacktestRequestDto,
  StrategyBacktestResultDto, StrategyEventDto, StrategyExecutionResultDto, StrategyFileDto, StrategyRecordDto, VersionDto,
} from './types';

const TEMPLATE = `"""
APEX Strategy Template
Subclass Strategy and override on_bar / on_tick.
"""
from apex_sdk import Strategy, Bar, Signal, Timeframe


class MyStrategy(Strategy):
    def on_init(self, params: dict) -> None:
        self.subscribe(["RELIANCE.NS"], Timeframe.M5)
        self.log("Strategy initialized")

    def on_stop(self) -> None:
        self.log("Strategy stopped")
`;

const RENAMED_FROM = 'Renamed from ';
const RENAMED_TO = 'Renamed to ';
const RECORDED = ['strategy.backtest', 'strategy.start', 'strategy.stop', 'strategy.rename', 'strategy.delete', 'strategy.restore'];

const fileName = (path: string) => path.split('/').pop() ?? 'strategy.py';
const fileOf = (path: string, content: string): StrategyFileDto => ({ name: fileName(path), path, content });

let files: StrategyFileDto[] = [fileOf('strategies/my_strategy.py', TEMPLATE)];

const find = (path: string) => files.find((f) => f.path === path);
const put = (path: string, content: string) => {
  files = [...files.filter((f) => f.path !== path), fileOf(path, content)];
};
const drop = (path: string) => { files = files.filter((f) => f.path !== path); };

// Files that exist when the app starts are registered as version 1 (the real app does this on startup).
if (import.meta.env.DEV) {
  for (const f of files) ledgerPut('strategy', f.path, f.content, 'system', 'Existing file registered');
  registerLedgerApplier('strategy', put);
}

/** The desktop app's path rules: relative, inside the strategy folder, ending in .py. */
function normalize(path: string): string {
  if (path.includes('..')) throw new Error("Path traversal detected: '..' not allowed");
  if (path.startsWith('/') || path.startsWith('\\')) throw new Error('Absolute paths not allowed');
  const rest = path.trim().replace(/^(strategies\/)+/, '');
  if (!rest) throw new Error('Strategy path must not be empty');
  if (rest.split('/').some((part) => part === '' || part === '.')) throw new Error('Strategy path must stay inside the strategies directory');
  if (!rest.endsWith('.py')) throw new Error('Strategy files must end in .py');
  return `strategies/${rest}`;
}

function refuseWhileRunning(ids: string[], doing: string) {
  for (const id of ids) {
    const session = mockRunningSession(id);
    if (session) throw new Error(`${id} has a running session on ${session.broker_id}. Stop it and wait for it to finish, then ${doing} it.`);
  }
}

const renamedTo = (record: VersionDto) => record.action === 'delete' && record.summary.startsWith(RENAMED_TO);

function renameSource(record: VersionDto): { id: string; version: number } | null {
  const found = record.action === 'rename' ? /^Renamed from (.+) version (\d+)$/.exec(record.summary) : null;
  return found ? { id: found[1], version: Number(found[2]) } : null;
}

interface Segment { id: string; records: VersionDto[]; since: string | null; until: string | null }

/** As `versioned_files::lineage`: the history followed back through earlier names, newest first. */
function lineage(id: string): Segment[] {
  const segments: Segment[] = [];
  let name = id;
  let upto = Infinity;
  let before = Infinity;
  let until: string | null = null;
  for (;;) {
    const history = ledgerHistoryOf('strategy', name);
    const records: VersionDto[] = [];
    let since: string | null = null;
    let earlier: { id: string; version: number; at: string; seq: number } | null = null;
    for (let i = history.length - 1; i >= 0; i -= 1) {
      const record = history[i];
      if (record.version > upto || record.seq >= before) continue;
      records.push(record);
      const source = renameSource(record);
      if (source) {
        since = record.ts;
        earlier = { ...source, at: record.ts, seq: record.seq };
        break;
      }
      if (i > 0 && renamedTo(history[i - 1])) {
        since = history[i - 1].ts;
        break;
      }
    }
    if (records.length === 0) break;
    segments.push({ id: name, records, since, until });
    if (!earlier) break;
    name = earlier.id;
    upto = earlier.version;
    before = earlier.seq;
    until = earlier.at;
  }
  return segments;
}

const token = (details: string | null, key: string) => details?.split(/\s+/).find((word) => word.startsWith(`${key}=`))?.slice(key.length + 1) ?? null;

function brokerIn(action: string, summary: string): string | null {
  if (action !== 'strategy.start' && action !== 'strategy.stop') return null;
  const at = summary.lastIndexOf(' on ');
  return at < 0 ? null : /^[A-Za-z0-9_-]+/.exec(summary.slice(at + 4))?.[0] ?? null;
}

function recordOf(path: string): StrategyRecordDto {
  const id = normalize(path);
  const segments = lineage(id);
  const events: StrategyEventDto[] = [];
  for (const entry of mockActivity()) {
    if (entry.kind !== 'strategy' || !RECORDED.includes(entry.action)) continue;
    const target = strategyId(entry.target_id);
    const at = Date.parse(entry.ts);
    const hadTheName = segments.length === 0 ? target === id : segments.some((s) => s.id === target
      && (!s.since || at >= Date.parse(s.since)) && (!s.until || at <= Date.parse(s.until)));
    if (!hadTheName) continue;
    const broker = brokerIn(entry.action, entry.summary);
    const version = token(entry.details, 'strategy_version');
    events.push({
      id: entry.id, ts: entry.ts, actor: entry.actor, action: entry.action, ok: entry.ok, summary: entry.summary, details: entry.details,
      strategy_id: target, version: version ? Number(version) : null, hash: token(entry.details, 'strategy_hash'),
      broker_id: broker, mode: broker ? (broker === 'paper' ? 'paper' : 'live') : null,
    });
  }
  return { path: id, versions: segments.flatMap((s) => s.records), events, truncated: false };
}

/** Run a change, writing it to the activity log whether it worked or not, as the commands do. */
function audited<T>(action: string, id: string, failed: string, change: () => T, done: (value: T) => { target: string; summary: string; details?: string } | null): T {
  try {
    const value = change();
    const entry = done(value);
    if (entry) recordMockActivity('user', action, 'strategy', entry.target, entry.summary, true, entry.details ?? null);
    return value;
  } catch (error) {
    recordMockActivity('user', action, 'strategy', id, failed, false, (error as Error).message);
    throw error;
  }
}

const provenance = (id: string) => {
  const head = ledgerHead('strategy', id);
  return head?.content_hash ? `strategy_version=${head.version} strategy_hash=${head.content_hash}` : null;
};

function write(actor: ActivityActor, id: string, content: string, verb: 'Created' | 'Saved') {
  put(id, content);
  ledgerPut('strategy', id, content, actor, `${verb} ${fileName(id)}`);
  recordMockActivity(actor, verb === 'Created' ? 'strategy.create' : 'strategy.save', 'strategy', id, `${verb} ${fileName(id)}`);
}

function rename(path: string, newName: string): StrategyFileDto {
  const from = strategyId(path);
  return audited('strategy.rename', from, `Could not rename ${from}`, () => {
    const invalid = strategyNameError(newName);
    if (invalid) throw new Error(invalid);
    const id = normalize(path);
    const file = find(id);
    if (!file) throw new Error(`Strategy file not found: ${id}`);
    const to = `${id.slice(0, id.lastIndexOf('/'))}/${strategyFileName(newName)}`;
    if (to === id) throw new Error('The strategy already has that name');
    if (to.toLowerCase() === id.toLowerCase()) throw new Error('The new name differs only in letter case; choose another name');
    refuseWhileRunning([id, to], 'rename');
    const taken = ledgerHead('strategy', to);
    if (find(to) || (taken && taken.action !== 'delete')) throw new Error(`${to} already exists`);
    if (taken && !renamedTo(taken)) throw new Error(`A deleted strategy called ${to} still has its history. Restore it, or choose another name`);
    const head = ledgerHead('strategy', id);
    if (!head || head.action === 'delete') throw new Error(`${id} was not found`);
    // The working file is what is on disk; the ledger content of its head is the same bytes.
    ledgerPut('strategy', to, file.content, 'user', `${RENAMED_FROM}${id} version ${head.version}`, { action: 'rename' });
    ledgerTombstone('strategy', id, 'user', `${RENAMED_TO}${to}`);
    drop(id);
    put(to, file.content);
    return { file: fileOf(to, file.content), version: head.version };
  }, ({ file, version }) => ({ target: file.path, summary: `Renamed ${from} to ${file.path}`, details: `from=${from} to=${file.path} from_version=${version}` })).file;
}

function remove(path: string): boolean {
  const target = strategyId(path);
  return audited('strategy.delete', target, `Could not delete ${target}`, () => {
    const id = normalize(path);
    refuseWhileRunning([id], 'delete');
    if (!find(id)) return false;
    ledgerTombstone('strategy', id, 'user', `Deleted ${fileName(id)}`);
    drop(id);
    return true;
  }, (removed) => (removed ? { target, summary: `Deleted ${target}` } : null));
}

function restoreVersion(path: string, fromPath: string, version: number): VersionDto {
  const target = strategyId(path);
  return audited('strategy.restore', target, `Restoring version ${version} of ${fromPath} into ${target} failed`, () => {
    const id = normalize(path);
    if (!find(id)) throw new Error(`Strategy file not found: ${id}`);
    if (!lineage(id).some((s) => s.id === fromPath && s.records.some((r) => r.version === version))) {
      throw new Error(`Version ${version} of ${fromPath} is not part of the history of ${id}`);
    }
    if (fromPath === id) {
      const { record, text } = ledgerRestoreVersion('strategy', id, version, 'user');
      put(id, text);
      return record;
    }
    const text = ledgerContent('strategy', fromPath, version).text;
    if (text === null) throw new Error('A delete marker has no content to restore.');
    put(id, text);
    return ledgerPut('strategy', id, text, 'user', `Restored version ${version} of ${fromPath}`).record;
  }, (record) => ({ target, summary: `Restored ${target} to version ${version} of ${fromPath} (saved as new version ${record.version}; nothing was erased)` }));
}

function run(path: string, paramsJson: string): StrategyExecutionResultDto {
  const id = normalize(path);
  if (!find(id)) throw new Error(`Strategy file not found: ${path}`);
  const params = JSON.parse(paramsJson || '{}') as { broker_id?: string; quantity?: number };
  const broker = params.broker_id ?? 'paper';
  const label = broker === 'paper' ? 'PAPER' : 'LIVE';
  const started = new Date().toISOString();
  recordMockActivity('user', 'strategy.start', 'strategy', id, `Started ${id}: RELIANCE.NS 5m on ${broker} (${label}), quantity ${params.quantity ?? 1}`, true, provenance(id), true);
  recordMockActivity('user', 'strategy.stop', 'strategy', id, `Stopped ${id} (RELIANCE.NS on ${broker}, 0 orders)`, true, provenance(id), true);
  return {
    success: true,
    output: [`Initializing strategy ${fileName(id)}`, 'Strategy initialized', `Strategy ${fileName(id)} stopped`],
    error: null,
    exit_code: 0,
    started_at: started,
    finished_at: new Date().toISOString(),
  };
}

/** What a spec wants a later backtest to say in place of the sample figures. */
export interface MockBacktestPatch {
  metrics?: Partial<BacktestMetricsDto>;
  open_position?: BacktestOpenPositionDto | null;
  warnings?: string[];
}
let backtestPatch: MockBacktestPatch = {};
export const setMockBacktest = (patch: MockBacktestPatch) => { backtestPatch = patch; };

/** What the desktop app says it assumed (`commands/strategy_sim.rs`), in the same words. */
function simulationOf(request: StrategyBacktestRequestDto, returns: number): BacktestSimulationDto {
  const symbol = request.symbol.trim().toUpperCase();
  const india = /\.(NS|BO)$/.test(symbol);
  const crypto = /^[A-Z0-9]{2,}(-(USD|USDT|USDC|INR|EUR|GBP|BTC|ETH)|\/(USDT|USDC|BTC|ETH)|USDT|USDC)$/.test(symbol);
  const weekly = request.timeframe === '1w';
  const perYear = weekly ? 365.25 / 7 : india ? 250 : crypto ? 365 : 252;
  const commission = request.commission_bps ?? 3;
  const slippage = request.slippage_bps ?? 2;
  const market = india ? 'an NSE or BSE symbol' : crypto ? 'a crypto symbol, which trades every day' : 'a symbol read as a weekday market';
  const fees = (commission > 0 ? `A flat commission of ${commission} basis points of each fill's value, on both sides, as entered.` : 'No commission.')
    + ' Taxes, exchange, regulatory and depository charges are not modelled.'
    + (india ? ' Include Indian statutory charges in the commission if they matter.' : '');
  const assumption = (id: string, label: string, text: string) => ({ id, label, text });
  return {
    engine: 'apex-sim',
    assumptions: [
      assumption('simulation', 'Simulation', 'Run on the apex-sim engine over historical bars: no order was sent anywhere. It is not a record or a forecast of trading.'),
      assumption('fill', 'Fills', 'Market orders. A signal given when a bar closes fills at the open of the next bar, never at the close it was decided on. An order fills whole whatever the bar\'s volume: market impact, latency and partial fills are not modelled.'),
      assumption('fees', 'Fees', fees),
      assumption('slippage', 'Slippage', slippage > 0 ? `${slippage} basis points against every fill: buys fill above the next open, sells below it.` : 'None: fills are at the next open exactly.'),
      assumption('size', 'Position size', `One fixed size of ${request.quantity ?? 10}: long holds it, flat holds nothing, and a repeated signal adds nothing. An order the account cannot cover at the signal bar's close is refused.`),
      assumption('short_selling', 'Short selling', request.allow_short
        ? 'Allowed: a short signal holds minus the trade size. A short sets aside its full value and the venue closes it if equity falls below half of it. Borrowing cost and availability are not modelled, and whether the market allows the short is not checked.'
        : 'Not allowed: the strategy trades long or flat.'),
      assumption('annualisation', 'Annualisation', `Sharpe ratio from ${returns} ${weekly ? 'weekly' : 'daily'} returns, annualised over ${weekly ? `${perYear.toFixed(2)} weeks a year` : `${perYear} trading days a year`} (${market}), with a risk-free rate of zero. Annualised return compounds the total return to a year.`),
    ],
    warnings: backtestPatch.warnings ?? ['A signal on the last bar had no next bar to fill on, so it did nothing.'],
    open_position: backtestPatch.open_position ?? null,
    return_periods: returns,
    periods_per_year: perYear,
    journal_hash: '5f0c1d9a7e3b4c62a18d4f7b9c0e2d6a5f0c1d9a7e3b4c62a18d4f7b9c0e2d6a',
  };
}

/** Whether the sample strategy asks to sell short, which the mock reads off its text. */
const SHORTS = /(Signal\([^)]*|direction\s*=\s*)["']short["']/;

function backtestResult(request: StrategyBacktestRequestDto): StrategyBacktestResultDto {
  const shorts = SHORTS.test(find(normalize(request.path))?.content ?? '');
  if (shorts && !request.allow_short) {
    throw new Error("ValueError: This run takes long and flat signals only (a backtest takes short signals when short selling is allowed for it); got 'short'");
  }
  const baseEquity = request.initial_capital ?? 100_000;
  const symbol = request.symbol || 'RELIANCE.NS';
  const now = Date.now();
  const day = 1000 * 60 * 60 * 24;
  const quantity = request.quantity ?? 10;
  const trade = (side: string, opened: number, entry: number, closed: number | null, exit: number | null, pnl: number, commission: number) => ({
    symbol, side, entry_time: new Date(now - day * opened).toISOString(), entry_price: entry,
    exit_time: closed === null ? null : new Date(now - day * closed).toISOString(), exit_price: exit, quantity, pnl, commission,
  });
  return {
    strategy_name: fileName(request.path),
    strategy_path: request.path,
    inferred_strategy: 'Authored Python strategy',
    symbol,
    timeframe: request.timeframe || '1d',
    bars_analyzed: 180,
    metrics: {
      total_return: 1_723.5, total_return_pct: 1_723.5 / baseEquity * 100, annualized_return_pct: 18.42, sharpe_ratio: 1.34,
      max_drawdown: 4_250, max_drawdown_pct: 4.25, total_trades: 2, winning_trades: 2, losing_trades: 0, win_rate: 100,
      profit_factor: null, avg_trade_pnl: 861.75, avg_win: 861.75, avg_loss: 0, max_consecutive_wins: 2, max_consecutive_losses: 0,
      final_equity: baseEquity + 1_723.5,
      ...backtestPatch.metrics,
    },
    // A short is opened by a sale and covered by a purchase.
    trades: shorts ? [
      trade('Sell', 20, 2518.4, null, null, 0, 7.6),
      trade('Buy', 20, 2518.4, 15, 2430.25, 866.7, 7.3),
      trade('Sell', 10, 2587.9, null, null, 0, 7.8),
      trade('Buy', 10, 2587.9, 4, 2498.6, 877.9, 7.5),
    ] : [
      trade('Buy', 20, 2430.25, null, null, 0, 7.3),
      trade('Sell', 20, 2430.25, 15, 2518.4, 852.1, 17.8),
      trade('Sell', 10, 2498.6, 4, 2587.9, 871.4, 18.2),
    ],
    equity_curve: Array.from({ length: 12 }, (_, index) => ({
      time: new Date(now - (11 - index) * day * 7).toISOString(),
      equity: baseEquity + index * 1100 + (index % 3 === 0 ? -320 : 0),
      drawdown: index % 3 === 0 ? 0.022 : 0.0,
    })),
    notes: [
      'Browser-mode mock backtest: using deterministic sample historical bars.',
      'In the desktop app, this runs against cached or live Yahoo Finance OHLCV data.',
    ],
    simulation: simulationOf(request, 179),
  };
}

function backtest(request: StrategyBacktestRequestDto): StrategyBacktestResultDto {
  const id = normalize(request.path);
  if (!find(id)) throw new Error(`Strategy file not found: ${request.path}`);
  const result = backtestResult(request);
  const symbol = request.symbol.trim().toUpperCase();
  recordMockActivity('user', 'strategy.backtest', 'strategy', id,
    `Backtested ${id} on ${symbol}: return ${result.metrics.total_return_pct.toFixed(2)}%, Sharpe ${result.metrics.sharpe_ratio?.toFixed(2) ?? 'not defined'}, ${result.trades.length} trades`,
    true, provenance(id), true);
  return result;
}

/** Answers the strategy file commands; `undefined` for anything else. */
export function handleStrategyMock(cmd: string, args: Record<string, unknown> | undefined): { value: unknown } | undefined {
  const text = (key: string) => String(args?.[key] ?? '');
  switch (cmd) {
    case 'list_strategy_files':
      return { value: [...files].sort((a, b) => a.path.localeCompare(b.path)).map((f) => ({ ...f })) };
    case 'create_strategy_file': {
      const id = normalize(text('path'));
      if (find(id)) throw new Error(`Strategy file already exists: ${text('path')}`);
      const content = (args?.content as string | undefined) ?? TEMPLATE;
      write('user', id, content, 'Created');
      return { value: fileOf(id, content) };
    }
    case 'save_strategy_file': {
      const id = normalize(text('path'));
      write('user', id, text('content'), 'Saved');
      return { value: fileOf(id, text('content')) };
    }
    case 'delete_strategy_file': return { value: remove(text('path')) };
    case 'rename_strategy_file': return { value: rename(text('path'), text('newName')) };
    case 'restore_strategy_version': return { value: restoreVersion(text('path'), text('fromPath'), Number(args?.version)) };
    case 'strategy_record': return { value: recordOf(text('path')) };
    case 'run_strategy_file': return { value: run(text('path'), text('paramsJson')) };
    case 'run_strategy_backtest': return { value: backtest(args?.request as StrategyBacktestRequestDto) };
    default: return undefined;
  }
}

/** The content of a strategy file, for the mock's approval of a run. */
export const mockStrategySource = (path: string): string | undefined => find(path)?.content;

/** Act as the Copilot saving a strategy file (specs only). */
export function writeStrategyAsCopilot(name: string, content: string = TEMPLATE): string {
  const path = `strategies/${name}`;
  write('copilot', path, content, 'Saved');
  return path;
}
