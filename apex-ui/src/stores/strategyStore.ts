// The strategy files being worked on. They live here rather than in a component so that switching
// section, tab, area or layout mode, or closing a tile, never discards an unsaved edit.
import { create } from 'zustand';
import { formatPct } from '../lib/format';
import {
  createStrategyFile, deleteStrategyFile, listStrategyFiles, renameStrategyFile, runStrategyBacktest, runStrategyFile, saveStrategyFile,
  stopStrategyFile,
} from '../lib/tauri';
import type { StrategyBacktestResultDto, StrategyFileDto } from '../lib/types';
import { useArtifactStore } from './artifactStore';

export type StrategyTab = 'code' | 'backtests' | 'runs' | 'versions';

export interface BacktestInputs {
  symbol: string;
  timeframe: string;
  from: string;
  to: string;
  quantity: number;
  capital: number;
  commissionBps: number;
  slippageBps: number;
  allowShort: boolean;
}

export interface BacktestState {
  busy: boolean;
  error: string | null;
  result: StrategyBacktestResultDto | null;
  /** What produced `result`: see `backtestKey`. */
  key: string;
}

export const NO_BACKTEST: BacktestState = { busy: false, error: null, result: null, key: '' };

/** Names a backtest by the code it ran and its inputs, so a changed one shows as stale. */
export const backtestKey = (content: string, inputs: BacktestInputs) => JSON.stringify([content, { ...inputs, symbol: inputs.symbol.trim().toUpperCase() }]);

export const TIMEFRAMES = ['1d', '4h', '1h', '15m', '5m', '1m', '1w'];

/** Why these inputs cannot be run, or `null`. */
export function backtestInputError(inputs: BacktestInputs): string | null {
  if (!inputs.symbol.trim()) return 'Enter a symbol.';
  if (!inputs.from || !inputs.to) return 'Choose both dates.';
  if (inputs.from >= inputs.to) return 'Start date must be earlier than end date.';
  if (!Number.isFinite(inputs.quantity) || inputs.quantity <= 0) return 'Trade size must be greater than zero.';
  if (!Number.isFinite(inputs.capital) || inputs.capital <= 0) return 'Initial capital must be greater than zero.';
  if (!(inputs.commissionBps >= 0) || !(inputs.slippageBps >= 0)) return 'Commission and slippage cannot be negative.';
  return null;
}

const dateInput = (date: Date) => new Date(date.getTime() - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 10);

function defaultInputs(): BacktestInputs {
  const from = new Date();
  from.setFullYear(from.getFullYear() - 2);
  return { symbol: 'RELIANCE.NS', timeframe: '1d', from: dateInput(from), to: dateInput(new Date()), quantity: 10, capital: 100_000, commissionBps: 3, slippageBps: 2, allowShort: false };
}

const message = (err: unknown, fallback: string) => (err instanceof Error ? err.message : typeof err === 'string' ? err : fallback);
const clock = () => new Date().toLocaleTimeString();

/** `key` of `map` moved to `next`, or dropped when there is no `next`. */
function moved<T>(map: Record<string, T>, key: string, next?: string): Record<string, T> {
  if (!(key in map)) return map;
  const { [key]: value, ...rest } = map;
  return next ? { ...rest, [next]: value } : rest;
}

interface StrategyState {
  /** Each file with the text in the editor, saved or not. */
  files: StrategyFileDto[];
  /** What is on disk, per path, as last seen. A file that differs from it has unsaved edits. */
  disk: Record<string, string>;
  /** Disk text that changed under unsaved edits, waiting for the user to choose. */
  conflicts: Record<string, string>;
  activePath: string | null;
  tab: StrategyTab;
  status: 'idle' | 'loading' | 'ready' | 'failed';
  loadError: string | null;
  error: string | null;
  savedAt: number;
  output: string[];
  /** How the last run started from this window ended, per path. */
  runs: Record<string, 'running' | 'stopped' | 'error'>;
  runBroker: string;
  runQuantity: number;
  runMinutes: number;
  inputs: BacktestInputs;
  /** The workspace symbol the inputs last followed. */
  followed: string | null;
  backtests: Record<string, BacktestState>;

  /** Read the files, or bring the open list up to date with them. Never overwrites unsaved edits. */
  sync: () => Promise<void>;
  select: (path: string) => void;
  setTab: (tab: StrategyTab) => void;
  edit: (path: string, content: string) => void;
  /** Take the disk text (`reload`) or keep the edits. */
  resolve: (path: string, reload: boolean) => void;
  save: (path: string) => Promise<boolean>;
  create: (name: string) => Promise<boolean>;
  /** Throws what the backend refused. */
  rename: (path: string, newName: string) => Promise<void>;
  /** Saves unsaved edits first, so they are in the history that a restore brings back. */
  remove: (path: string) => Promise<void>;
  run: (path: string) => Promise<void>;
  /** Ask a session to stop, under the path it was started with. */
  stop: (path: string) => Promise<void>;
  note: (line: string) => void;
  clearOutput: () => void;
  setError: (error: string | null) => void;
  setRun: (patch: Partial<Pick<StrategyState, 'runBroker' | 'runQuantity' | 'runMinutes'>>) => void;
  setInputs: (patch: Partial<BacktestInputs>) => void;
  follow: (symbol: string) => void;
  /** `saveFirst` saves the edits and tests them; without it the saved file is tested as it is. */
  backtest: (path: string, saveFirst: boolean) => Promise<void>;
}

export const isDirty = (state: Pick<StrategyState, 'disk'>, file: StrategyFileDto) => state.disk[file.path] !== file.content;

// A listing read while a file is being written may hold the old text: such a read is thrown away.
let writes = 0;
let writing: Promise<unknown> = Promise.resolve();
let loading: Promise<void> | null = null;
let listening = false;

function written<T>(change: () => Promise<T>): Promise<T> {
  writes += 1;
  const done = writing.then(change).finally(() => { writes += 1; });
  writing = done.catch(() => {});
  return done;
}

export const useStrategyStore = create<StrategyState>((set, get) => {
  const find = (path: string) => get().files.find((f) => f.path === path);

  /** Merge a listing into the open files without disturbing the user. */
  const merge = (listed: StrategyFileDto[]) => {
    set((state) => {
      const remote = new Map(listed.map((f) => [f.path, f]));
      const disk = { ...state.disk };
      const conflicts: Record<string, string> = {};
      const files: StrategyFileDto[] = [];
      for (const file of state.files) {
        const onDisk = remote.get(file.path);
        const base = disk[file.path];
        const clean = file.content === base;
        if (!onDisk) {
          // Gone from disk. A file with unsaved edits stays; otherwise it goes.
          if (clean) delete disk[file.path];
          else files.push(file);
          continue;
        }
        remote.delete(file.path);
        disk[file.path] = onDisk.content;
        if (clean) {
          files.push(onDisk);
          continue;
        }
        files.push(file);
        const changed = onDisk.content !== base || file.path in state.conflicts;
        if (changed && file.content !== onDisk.content) conflicts[file.path] = onDisk.content;
      }
      for (const file of remote.values()) {
        disk[file.path] = file.content;
        files.push(file);
      }
      files.sort((a, b) => a.path.localeCompare(b.path));
      const activePath = files.some((f) => f.path === state.activePath) ? state.activePath : files[0]?.path ?? null;
      return { files, disk, conflicts, activePath, status: 'ready', loadError: null };
    });
  };

  const read = async () => {
    if (get().status !== 'ready') set({ status: 'loading' });
    // A few tries: each is discarded if something was written while it ran.
    for (let attempt = 0; attempt < 5; attempt += 1) {
      await writing;
      const seen = writes;
      let listed: StrategyFileDto[];
      try {
        listed = await listStrategyFiles();
        if (!Array.isArray(listed)) throw new Error('The app did not list strategies.');
      } catch (err) {
        set((state) => ({ status: state.status === 'ready' ? 'ready' : 'failed', loadError: message(err, 'Failed to load strategy files') }));
        return;
      }
      if (seen === writes) {
        merge(listed);
        return;
      }
    }
  };

  const persist = (path: string) => written(async () => {
    const file = find(path);
    if (!file) throw new Error(`Strategy file not found: ${path}`);
    const saved = await saveStrategyFile(path, file.content);
    // Whatever was typed while the save was on its way stays in the editor, unsaved.
    set((state) => ({ disk: { ...state.disk, [path]: saved.content }, conflicts: moved(state.conflicts, path) }));
    return saved;
  });

  const patchBacktest = (path: string, patch: Partial<BacktestState>) =>
    set((state) => ({ backtests: { ...state.backtests, [path]: { ...(state.backtests[path] ?? NO_BACKTEST), ...patch } } }));

  return {
    files: [], disk: {}, conflicts: {}, activePath: null, tab: 'code', status: 'idle', loadError: null, error: null, savedAt: 0,
    output: [], runs: {}, runBroker: 'paper', runQuantity: 1, runMinutes: 30, inputs: defaultInputs(), followed: null, backtests: {},

    sync: () => {
      if (!listening) {
        listening = true;
        // Once for the life of the window, so output is kept while no strategy page is open.
        void import('@tauri-apps/api/event')
          .then(({ listen }) => listen<{ path: string; line: string }>('strategy-output', (event) => get().note(`[${event.payload.path}] ${event.payload.line}`)))
          .catch(() => { /* the browser has no event channel */ });
      }
      if (get().status === 'ready') return read();
      loading ??= read().finally(() => { loading = null; });
      return loading;
    },
    select: (path) => {
      if (find(path)) {
        set({ activePath: path, error: null });
        useArtifactStore.getState().dismissTouched('strategy', path);
      }
    },
    setTab: (tab) => set({ tab }),
    edit: (path, content) => set((state) => ({ files: state.files.map((f) => (f.path === path ? { ...f, content } : f)) })),
    resolve: (path, reload) => set((state) => {
      const text = state.conflicts[path];
      return {
        files: reload && text !== undefined ? state.files.map((f) => (f.path === path ? { ...f, content: text } : f)) : state.files,
        conflicts: moved(state.conflicts, path),
      };
    }),
    save: async (path) => {
      try {
        await persist(path);
        set({ savedAt: Date.now(), error: null });
        return true;
      } catch (err) {
        set({ error: message(err, 'Failed to save strategy') });
        return false;
      }
    },
    create: async (name) => {
      const typed = name.trim() || `strategy_${get().files.length + 1}`;
      const file = typed.endsWith('.py') ? typed : `${typed}.py`;
      try {
        const created = await written(() => createStrategyFile(`strategies/${file}`));
        set((state) => ({
          files: [...state.files.filter((f) => f.path !== created.path), created].sort((a, b) => a.path.localeCompare(b.path)),
          disk: { ...state.disk, [created.path]: created.content },
          activePath: created.path, status: 'ready', error: null,
        }));
        return true;
      } catch (err) {
        set({ error: message(err, 'Failed to create strategy file') });
        return false;
      }
    },
    rename: (path, newName) => written(async () => {
      const before = find(path);
      const wasActive = get().activePath === path;
      const renamed = await renameStrategyFile(path, newName);
      set((state) => {
        const old = state.files.find((f) => f.path === path) ?? before;
        // Unsaved edits move with the file and stay unsaved.
        const unsaved = old && old.content !== (state.disk[path] ?? before?.content) ? old.content : null;
        const files = [...state.files.filter((f) => f.path !== path && f.path !== renamed.path), { ...renamed, content: unsaved ?? renamed.content }];
        return {
          files: files.sort((a, b) => a.path.localeCompare(b.path)),
          disk: { ...moved(state.disk, path), [renamed.path]: renamed.content },
          conflicts: moved(state.conflicts, path, renamed.path),
          backtests: moved(state.backtests, path, renamed.path),
          runs: moved(state.runs, path, renamed.path),
          activePath: wasActive ? renamed.path : state.activePath,
          error: null,
        };
      });
    }),
    remove: async (path) => {
      const file = find(path);
      if (file && isDirty(get(), file)) await persist(path);
      await written(async () => {
        await deleteStrategyFile(path);
        set((state) => {
          const index = state.files.findIndex((f) => f.path === path);
          const files = state.files.filter((f) => f.path !== path);
          return {
            files,
            disk: moved(state.disk, path),
            conflicts: moved(state.conflicts, path),
            backtests: moved(state.backtests, path),
            runs: moved(state.runs, path),
            activePath: state.activePath === path ? files[Math.min(Math.max(index, 0), files.length - 1)]?.path ?? null : state.activePath,
            error: null,
          };
        });
      });
    },
    run: async (path) => {
      const { runBroker, runQuantity, runMinutes } = get();
      const file = find(path);
      if (!file || !Number.isFinite(runQuantity) || runQuantity <= 0) return;
      const outcome = (state: 'running' | 'stopped' | 'error') => set((s) => ({ runs: { ...s.runs, [path]: state } }));
      outcome('running');
      set({ error: null });
      get().note(`[${clock()}] Running ${file.name} on ${runBroker}...`);
      try {
        await persist(path);
        const result = await runStrategyFile(path, { quantity: runQuantity, broker_id: runBroker, duration_minutes: runMinutes });
        result.output.forEach((line) => get().note(line));
        if (result.error) get().note(`Error: ${result.error}`);
        outcome(result.success ? 'stopped' : 'error');
        if (!result.success) set({ error: result.error ?? 'Strategy execution failed' });
      } catch (err) {
        const text = message(err, 'Strategy execution failed');
        get().note(`Error: ${text}`);
        outcome('error');
        set({ error: text });
      }
    },
    stop: async (path) => {
      try {
        await stopStrategyFile(path);
        get().note(`[${clock()}] Stop requested for ${path}`);
      } catch (err) {
        set({ error: message(err, 'Could not stop the session') });
      }
    },
    note: (line) => set((state) => ({ output: [...state.output.slice(-500), line] })),
    clearOutput: () => set({ output: [] }),
    setError: (error) => set({ error }),
    setRun: (patch) => set(patch),
    setInputs: (patch) => set((state) => ({ inputs: { ...state.inputs, ...patch } })),
    follow: (symbol) => {
      if (symbol && symbol !== get().followed) set((state) => ({ followed: symbol, inputs: { ...state.inputs, symbol } }));
    },
    backtest: async (path, saveFirst) => {
      const { inputs, backtests } = get();
      const file = find(path);
      if (!file || backtests[path]?.busy || backtestInputError(inputs)) return;
      const tested = saveFirst ? file.content : get().disk[path] ?? file.content;
      patchBacktest(path, { busy: true, error: null });
      get().note(`[${clock()}] Backtesting ${file.name} on ${inputs.symbol}...`);
      try {
        if (saveFirst && isDirty(get(), file)) await persist(path);
        const result = await runStrategyBacktest({
          path,
          symbol: inputs.symbol.trim().toUpperCase(),
          timeframe: inputs.timeframe,
          from: inputs.from,
          to: inputs.to,
          quantity: inputs.quantity,
          initial_capital: inputs.capital,
          commission_bps: inputs.commissionBps,
          slippage_bps: inputs.slippageBps,
          allow_short: inputs.allowShort,
        });
        patchBacktest(path, { busy: false, result, key: backtestKey(tested, inputs) });
        get().note(`[${clock()}] Backtest complete: ${formatPct(result.metrics.total_return_pct)} total return over ${result.bars_analyzed} bars`);
      } catch (err) {
        const text = message(err, 'Strategy backtest failed');
        patchBacktest(path, { busy: false, result: null, error: text });
        get().note(`Backtest error: ${text}`);
      }
    },
  };
});
