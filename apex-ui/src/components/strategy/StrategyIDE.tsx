import React, { useEffect, useRef, useState } from 'react';
import { Circle, CircleAlert, CircleDot, CirclePlay, Pencil, Save, Trash2 } from 'lucide-react';
import { strategyId } from '../../lib/strategyNames';
import { buildThread } from '../../lib/strategyThread';
import { useArtifactStore, touchedKey } from '../../stores/artifactStore';
import { useNavStore } from '../../stores/navStore';
import { isDirty, useStrategyStore, type StrategyTab } from '../../stores/strategyStore';
import { VersionHistory } from '../audit/VersionHistory';
import { Button } from '../ui/button';
import { buttonVariants } from '../ui/buttonVariants';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '../ui/tabs';
import { BacktestRunner } from './BacktestRunner';
import { CodeEditor } from './CodeEditor';
import { Recorded } from './Recorded';
import { RunControls } from './RunControls';
import { SessionRow } from './SessionRow';
import { DeleteDialog, RenameDialog } from './StrategyDialogs';
import { StrategyList } from './StrategyList';
import { StrategyThread } from './StrategyThread';
import { useStrategyRecord, useStrategySessions, type Sessions } from './useStrategyData';
import { VersionsTab } from './VersionsTab';

const SAVED_MS = 2000;

const RUN_STATES = {
  idle: { label: 'Idle', icon: Circle, className: 'text-text-3' },
  running: { label: 'Running', icon: CirclePlay, className: 'text-accent' },
  stopped: { label: 'Stopped', icon: CircleDot, className: 'text-text-3' },
  error: { label: 'Error', icon: CircleAlert, className: 'text-danger' },
};

/** "File saved", for a moment after each save made while the page is open. */
function useSavedNotice(): boolean {
  const savedAt = useStrategyStore((s) => s.savedAt);
  const first = useRef(savedAt);
  const [shown, setShown] = useState(false);
  useEffect(() => {
    if (savedAt === first.current) return;
    setShown(true);
    const timer = setTimeout(() => setShown(false), SAVED_MS);
    return () => clearTimeout(timer);
  }, [savedAt]);
  return shown;
}

const Output: React.FC = () => {
  const output = useStrategyStore((s) => s.output);
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [output]);
  return (
    <div className="flex h-32 shrink-0 flex-col border-t border-border" data-testid="strategy-output">
      <div className="flex shrink-0 items-center justify-between gap-2 px-4 py-1">
        <h3 className="text-xs font-medium text-text-2">Output</h3>
        <Button size="compact" variant="ghost" onClick={() => useStrategyStore.getState().clearOutput()}>Clear</Button>
      </div>
      <div ref={box} className="min-h-0 flex-1 overflow-auto px-4 pb-1 font-mono text-xs" tabIndex={0} role="log" aria-label="Strategy output">
        {output.length === 0 ? <p className="text-text-3">Nothing has been run since APEX started.</p> : output.map((line, i) => {
          const failed = /error/i.test(line);
          return <div key={`${i}-${line.slice(0, 20)}`} className={failed ? 'break-words text-danger' : 'break-words text-text-2'} data-testid={failed ? 'strategy-error' : undefined}>{line}</div>;
        })}
      </div>
    </div>
  );
};

/** The sessions of one strategy that the app still holds, running or finished. */
const OwnSessions: React.FC<{ path: string; sessions: Sessions }> = ({ path, sessions }) => {
  const mine = sessions.details.filter((s) => strategyId(s.path) === path);
  const active = sessions.activeOf(path);
  // Named as running before the app has details of it.
  const starting = active && !active.session ? active.path : null;
  return (
    <section className="flex flex-col gap-2">
      <h3 className="text-sm font-semibold">Sessions</h3>
      {mine.length === 0 && !starting ? <p className="text-sm text-text-2">No session of this strategy since APEX started.</p> : (
        <ul className="divide-y divide-border border-y border-border">
          {starting && <SessionRow path={starting} />}
          {mine.map((s) => <SessionRow key={`${s.path}-${s.started_at}`} path={s.path} session={s} />)}
        </ul>
      )}
    </section>
  );
};

/**
 * One page per strategy: how far it has got, and its code, backtests, runs and versions. The files
 * and their unsaved edits live in the strategy store, so this can be unmounted at any time.
 */
const StrategyIDEInner: React.FC<{ defaultSymbol?: string }> = ({ defaultSymbol }) => {
  const files = useStrategyStore((s) => s.files);
  const disk = useStrategyStore((s) => s.disk);
  const activePath = useStrategyStore((s) => s.activePath);
  const tab = useStrategyStore((s) => s.tab);
  const status = useStrategyStore((s) => s.status);
  const loadError = useStrategyStore((s) => s.loadError);
  const error = useStrategyStore((s) => s.error);
  const conflicts = useStrategyStore((s) => s.conflicts);
  const lastRuns = useStrategyStore((s) => s.runs);
  const { setTab, edit, save, resolve, setError, sync } = useStrategyStore.getState();

  const file = files.find((f) => f.path === activePath);
  const dirty = file ? isDirty({ disk }, file) : false;
  const sessions = useStrategySessions();
  const record = useStrategyRecord(file?.path ?? null);
  const active = file ? sessions.activeOf(file.path) : undefined;
  const runState = active ? 'running' : file ? lastRuns[file.path] ?? 'idle' : 'idle';
  const saved = useSavedNotice();

  const [naming, setNaming] = useState<string | null>(null);
  const [dialog, setDialog] = useState<{ kind: 'rename' | 'delete'; path: string } | null>(null);
  const asked = dialog ? files.find((f) => f.path === dialog.path) : undefined;

  // Read on opening, and again when something else (the Copilot, a restore) changes a file.
  const changed = useArtifactStore((s) => s.versions.strategy);
  useEffect(() => { void sync(); }, [changed, sync]);
  useEffect(() => { if (defaultSymbol) useStrategyStore.getState().follow(defaultSymbol); }, [defaultSymbol]);

  const touched = useArtifactStore((s) => (activePath ? s.copilotTouched[touchedKey('strategy', activePath)] !== undefined : false));

  // "Open" from the Copilot, the activity log or the Run area: that strategy's code.
  const request = useNavStore((s) => s.request);
  const handled = useRef<number | null>(null);
  useEffect(() => {
    if (!request || request.kind !== 'strategy' || status === 'idle' || status === 'loading' || handled.current === request.nonce) return;
    handled.current = request.nonce;
    const { id, nonce } = request;
    const clear = () => useNavStore.getState().clear(nonce);
    if (!id) { clear(); return; }
    const open = () => {
      const state = useStrategyStore.getState();
      const found = state.files.find((f) => f.path === strategyId(id));
      if (!found) return false;
      state.select(found.path);
      state.setTab('code');
      return true;
    };
    if (open()) clear();
    else void sync().then(() => { open(); clear(); });
  }, [request, status, files, sync]);

  const state = RUN_STATES[runState];
  const StateIcon = state.icon;
  const stages = file ? buildThread({ path: file.path, record: record.record, sessions: sessions.details, dirty }) : [];

  return (
    <div className="flex h-full min-h-0 min-w-0 flex-1 bg-surface text-text" data-testid="strategy-ide">
      <StrategyList running={sessions.running} naming={naming} onNaming={setNaming} />
      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-auto">
        {tab !== 'runs' && sessions.active.length > 0 && (
          <div className="shrink-0 border-b border-border" data-testid="paper-strategy-sessions">
            <ul className="max-h-32 divide-y divide-border overflow-auto" aria-label="Running strategy sessions">
              {sessions.active.map((s) => <SessionRow key={s.path} path={s.path} session={s.session} />)}
            </ul>
          </div>
        )}
        {error && (
          <div role="alert" className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-4 py-2 text-sm text-danger" data-testid="strategy-error-banner">
            <CircleAlert size={16} strokeWidth={1.5} aria-hidden="true" className="shrink-0" />
            <span className="min-w-0 flex-1 break-words">{error}</span>
            <Button size="compact" variant="ghost" onClick={() => setError(null)}>Dismiss</Button>
          </div>
        )}
        {loadError && (
          <div role="alert" className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-4 py-2 text-sm text-danger" data-testid="strategy-load-error">
            <span className="min-w-0 flex-1 break-words">Could not load strategy files: {loadError}</span>
            <Button size="compact" onClick={() => void sync()}>Try again</Button>
          </div>
        )}

        {!file && status === 'ready' && (
          <div className="m-auto flex flex-col items-center gap-2 p-4 text-center" data-testid="strategy-empty">
            <p className="text-sm text-text-2">No strategies yet.</p>
            <Button size="compact" onClick={() => setNaming('')}>New strategy</Button>
          </div>
        )}
        {!file && (status === 'idle' || status === 'loading') && (
          <div aria-label="Loading strategy files" className="flex flex-col gap-3 p-4">
            {[0, 1, 2].map((i) => <span key={i} className="block h-6 rounded bg-surface-2" />)}
          </div>
        )}

        {file && (
          <>
            <header className="flex shrink-0 flex-wrap items-center gap-3 border-b border-border px-4 py-2">
              <div className="mr-auto min-w-0">
                <h2 className="truncate text-xl font-semibold" data-testid="strategy-title">{file.name}</h2>
                <p className="flex flex-wrap items-center gap-x-3 text-xs text-text-2">
                  <span className="min-w-0 break-all">{file.path}</span>
                  <span className="inline-flex items-center gap-1" data-testid="pipeline-status" data-status={runState}>
                    <StateIcon size={16} strokeWidth={1.5} aria-hidden="true" className={state.className} />
                    {state.label}
                  </span>
                  {dirty && <span className="font-medium text-text" data-testid="strategy-unsaved">Unsaved changes</span>}
                  {saved && <span role="status" data-testid="save-confirmation">File saved</span>}
                </p>
              </div>
              <div className="flex flex-wrap gap-2">
                <Button size="compact" onClick={() => void save(file.path)} data-testid="save-strategy">
                  <Save size={16} strokeWidth={1.5} aria-hidden="true" />
                  Save
                </Button>
                <VersionHistory kind="strategy" id={file.path} buttonLabel="History" className={buttonVariants({ size: 'compact', variant: 'ghost' })} />
                <Button size="compact" variant="ghost" onClick={() => setDialog({ kind: 'rename', path: file.path })} data-testid="strategy-rename">
                  <Pencil size={16} strokeWidth={1.5} aria-hidden="true" />
                  Rename
                </Button>
                <Button size="compact" variant="destructive" onClick={() => setDialog({ kind: 'delete', path: file.path })} data-testid="strategy-delete">
                  <Trash2 size={16} strokeWidth={1.5} aria-hidden="true" />
                  Delete
                </Button>
              </div>
            </header>

            {conflicts[file.path] !== undefined && (
              <div role="alert" className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border bg-surface-2 px-4 py-2 text-sm" data-testid="copilot-changed-banner">
                <CircleAlert size={16} strokeWidth={1.5} aria-hidden="true" className="shrink-0" />
                <span className="min-w-0 flex-1 break-words">{touched ? 'Changed by Copilot' : 'Changed on disk'}: {file.name} was updated, and you have unsaved edits.</span>
                <Button size="compact" onClick={() => resolve(file.path, true)} title="Discard your edits and load the new version" data-testid="copilot-changed-reload">Reload</Button>
                <Button size="compact" onClick={() => resolve(file.path, false)} title="Keep your edits; saving makes them the newest version" data-testid="copilot-changed-keep">Keep mine</Button>
              </div>
            )}

            <StrategyThread stages={stages} onOpen={setTab} />

            <Tabs value={tab} onValueChange={(value) => setTab(value as StrategyTab)} className="flex min-h-96 flex-1 flex-col">
              <TabsList className="flex shrink-0 flex-wrap gap-1 border-b border-border px-3 py-1" aria-label="Parts of this strategy">
                <TabsTrigger value="code" data-testid="strategy-tab-code">Code</TabsTrigger>
                <TabsTrigger value="backtests" data-testid="strategy-backtest-setup">Backtests</TabsTrigger>
                <TabsTrigger value="runs" data-testid="strategy-tab-runs">Runs</TabsTrigger>
                <TabsTrigger value="versions" data-testid="strategy-tab-versions">Versions</TabsTrigger>
              </TabsList>
              {(tab === 'code' || tab === 'runs') && <RunControls key={file.path} path={file.path} running={Boolean(active)} sessionKey={active?.path ?? null} />}
              {/* The editor stays mounted behind the other tabs, with its cursor and scroll. */}
              <TabsContent value="code" forceMount className="flex min-h-0 flex-1 flex-col data-[state=inactive]:hidden">
                <CodeEditor value={file.content} onChange={(value) => edit(file.path, value)} onSave={() => void save(file.path)} />
                <Output />
              </TabsContent>
              <TabsContent value="backtests" className="min-h-0 flex-1 overflow-auto p-4" data-testid="strategy-backtest-panel">
                <div className="flex flex-col gap-8">
                  <BacktestRunner path={file.path} />
                  <Recorded
                    title="Recorded backtests"
                    state={record}
                    pick={(e) => e.action === 'strategy.backtest'}
                    testId="recorded-backtest"
                    empty="No backtest is recorded for this strategy."
                    note="APEX records one summary line for each backtest. Full results are kept only until APEX is closed."
                  />
                </div>
              </TabsContent>
              <TabsContent value="runs" className="min-h-0 flex-1 overflow-auto p-4" data-testid="strategy-runs">
                <div className="flex flex-col gap-8">
                  <p className="max-w-reading text-xs text-text-3">
                    A session uses the symbol and the 1m, 5m or 15m interval in your code. It stops after its minutes or 90 seconds without fresh data, and asks to close what it opened.
                  </p>
                  <OwnSessions path={file.path} sessions={sessions} />
                  <Recorded
                    title="Recorded runs"
                    state={record}
                    pick={(e) => e.action === 'strategy.start' || e.action === 'strategy.stop'}
                    testId="recorded-run"
                    empty="No paper or live run is recorded for this strategy."
                    note="From the activity log. A session's output is kept only until APEX is closed."
                  />
                </div>
              </TabsContent>
              <TabsContent value="versions" className="min-h-0 flex-1 overflow-auto p-4">
                <VersionsTab key={file.path} path={file.path} state={record} dirty={dirty} />
              </TabsContent>
            </Tabs>
          </>
        )}
      </div>
      {dialog?.kind === 'rename' && asked && <RenameDialog key={asked.path} file={asked} running={sessions.running(asked.path)} onClose={() => setDialog(null)} />}
      {dialog?.kind === 'delete' && asked && (
        <DeleteDialog
          key={asked.path}
          file={asked}
          dirty={isDirty({ disk }, asked)}
          running={sessions.running(asked.path)}
          last={sessions.details.find((s) => strategyId(s.path) === asked.path)}
          onClose={() => setDialog(null)}
        />
      )}
    </div>
  );
};

export const StrategyIDE = React.memo(StrategyIDEInner);
StrategyIDE.displayName = 'StrategyIDE';
