import React, { useEffect, useMemo, useRef, useState } from 'react';
import { CircleAlert, Info, Power, PowerOff, RefreshCw, ScrollText, Square, SquareArrowOutUpRight } from 'lucide-react';
import { useRunSources } from '../../hooks/useRunSources';
import { useBrokerAccess } from '../../lib/brokerAccess';
import { formatQuantity, formatTimestamp } from '../../lib/format';
import { isLiveRule } from '../../lib/liveRules';
import { isWorking } from '../../lib/orders';
import { buildRuns, sessionName, type RunRow } from '../../lib/runs';
import { setAutomationEnabled, stopStrategyFile } from '../../lib/tauri';
import type { AutomationDto } from '../../lib/types';
import { useBrokerStore } from '../../stores/brokerStore';
import { useLiveStore } from '../../stores/liveStore';
import { openItem } from '../../stores/navStore';
import { useOrderStore } from '../../stores/orderStore';
import { useRiskStore } from '../../stores/riskStore';
import { useRunStore, type RunModeFilter, type RunShowFilter } from '../../stores/runStore';
import { DataGrid, type RowAction } from '../app/DataGrid';
import { Button } from '../ui/button';
import { Select } from '../ui/select';
import { EnableAutomationDialog } from './EnableAutomationDialog';
import { runColumns } from './runColumns';
import { RunDetail } from './RunDetail';
import { StopSessionDialog } from './StopSessionDialog';

/** "Overdue" appears without anything else changing. */
const CLOCK_MS = 5000;

function useNow(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), CLOCK_MS);
    return () => clearInterval(timer);
  }, []);
  return now;
}

const icon = (Icon: typeof Power) => <Icon size={16} strokeWidth={1.5} aria-hidden="true" />;
const message = (err: unknown) => (err instanceof Error ? err.message : String(err));

type Command = 'stop' | 'off' | 'on';
type Question = { command: 'stop'; key: string } | { command: 'on'; rule: AutomationDto };

/** Every strategy session and automation in one grid: what it is doing, and the way to stop it. */
export const RunPanel: React.FC = () => {
  const { sessions, rules, loading, error, refresh } = useRunSources();
  const positions = useOrderStore((s) => s.positions);
  const positionsRead = useOrderStore((s) => s.positionsRead);
  const openOrders = useOrderStore((s) => s.openOrders);
  const activeBrokerId = useBrokerStore((s) => s.activeBrokerId);
  const access = useBrokerAccess();
  const armed = useLiveStore((s) => s.status.armed);
  const liveHalted = useLiveStore((s) => s.status.halted);
  const halted = useRiskStore((s) => s.status.is_halted) || liveHalted;
  const { mode, show, switchedOnAt, setMode, setShow, noteSwitchedOn } = useRunStore();
  const now = useNow();

  const [stopping, setStopping] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const [failure, setFailure] = useState<{ key: string; command: Command; text: string } | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [question, setQuestion] = useState<Question | null>(null);
  const [detail, setDetail] = useState<string | null>(null);
  const [refocus, setRefocus] = useState<string | null>(null);
  const panel = useRef<HTMLDivElement>(null);

  // The button pressed is disabled while it works, or gone afterwards: focus stays with its run.
  useEffect(() => {
    if (!refocus) return;
    setRefocus(null);
    if (document.activeElement && document.activeElement !== document.body) return;
    const row = [...(panel.current?.querySelectorAll<HTMLElement>('[data-run]') ?? [])].find((element) => element.dataset.run === refocus);
    (row?.querySelector<HTMLElement>('[data-testid^="run-switch-"]') ?? row)?.focus();
  }, [refocus]);

  const rows = useMemo(() => {
    const built = buildRuns({ sessions, rules, positions, positionsRead, activeBrokerId, access, ctx: { armed, halted, now, switchedOnAt }, stopping });
    // Live before paper, then by name: a row does not move away when it is switched.
    return built.sort((a, b) => Number(b.live) - Number(a.live) || a.name.localeCompare(b.name));
  }, [sessions, rules, positions, positionsRead, activeBrokerId, access, armed, halted, now, switchedOnAt, stopping]);
  const shown = rows.filter((r) => (mode === 'all' || r.live === (mode === 'live')) && (show === 'all' || r.active));
  const active = rows.filter((r) => r.active);

  // A session that has ended is no longer stopping.
  useEffect(() => {
    setStopping((current) => {
      const still = [...current].filter((path) => sessions.some((s) => s.path === path && (s.state === 'running' || s.state === 'starting')));
      return still.length === current.size ? current : new Set(still);
    });
  }, [sessions]);

  const without = (key: string) => (current: ReadonlySet<string>) => new Set([...current].filter((k) => k !== key));

  const stop = async (row: RunRow) => {
    const path = row.session!.path;
    setFailure(null);
    setStopping((current) => new Set(current).add(path));
    try {
      await stopStrategyFile(path);
      await refresh();
    } catch (err) {
      setStopping(without(path));
      setFailure({ key: row.key, command: 'stop', text: `Could not stop ${row.name}: ${message(err)}` });
    }
    setRefocus(row.key);
  };

  const switchRule = async (row: RunRow, on: boolean) => {
    const rule = row.rule!;
    setFailure(null);
    setNotice(null);
    setBusy((current) => new Set(current).add(row.key));
    try {
      if (!(await setAutomationEnabled(rule.id, on))) throw new Error('The rule no longer exists.');
      if (on) noteSwitchedOn(rule.id);
      else {
        // Off means no further orders; it does not undo the ones already made.
        const { state: held, quantity } = row.position;
        const waiting = openOrders.some((o) => isWorking(o) && o.broker_id === rule.broker_id && o.symbol.toUpperCase() === rule.symbol.toUpperCase());
        const left = [
          (held === 'long' || held === 'short') && `The ${held} position of ${formatQuantity(quantity)} ${rule.symbol} stays open.`,
          waiting && `A working order on ${rule.symbol} is not cancelled.`,
        ].filter(Boolean);
        if (left.length > 0) setNotice(`${rule.name} is off. ${left.join(' ')}`);
      }
      await refresh();
    } catch (err) {
      setFailure({ key: row.key, command: on ? 'on' : 'off', text: `Could not switch ${on ? 'on' : 'off'} ${row.name}: ${message(err)}` });
    } finally {
      setBusy(without(row.key));
      setRefocus(row.key);
    }
  };

  /** Ask where it matters, otherwise do it. */
  const request = (row: RunRow, command: Command) => {
    if (command === 'stop') {
      if (row.live || row.session!.held) setQuestion({ command: 'stop', key: row.key });
      else void stop(row);
    } else if (command === 'on' && row.rule && isLiveRule(row.rule)) {
      setFailure(null);
      setQuestion({ command: 'on', rule: row.rule! });
    } else void switchRule(row, command === 'on');
  };

  const actions = (row: RunRow): RowAction[] => {
    const list: RowAction[] = [{ id: 'logs', label: `Logs of ${row.name}`, icon: icon(ScrollText), testId: 'run-logs', onSelect: () => setDetail(row.key) }];
    if (row.session && row.active) {
      list.push({ id: 'stop', label: `Stop ${row.name}`, icon: icon(Square), testId: 'run-stop', destructive: true, disabled: stopping.has(row.session.path), onSelect: () => request(row, 'stop') });
    }
    if (row.rule?.enabled) {
      // Never blocked: switching off only reduces what can happen. One id for both, so the button stays put.
      list.push({ id: 'switch', label: `Switch off ${row.name}`, icon: icon(PowerOff), testId: 'run-switch-off', disabled: busy.has(row.key), onSelect: () => request(row, 'off') });
    } else if (row.rule) {
      const blocked = row.live ? access(row.brokerId).blocked : null;
      list.push({ id: 'switch', label: `Switch on ${row.name}`, icon: icon(Power), testId: 'run-switch-on', disabled: Boolean(blocked) || busy.has(row.key), reason: blocked ?? undefined, onSelect: () => request(row, 'on') });
    }
    list.push({
      id: 'open',
      label: row.rule ? `Open ${row.name} in Automations` : `Open ${row.name} in the Strategy IDE`,
      icon: icon(SquareArrowOutUpRight),
      testId: 'run-open',
      onSelect: () => (row.rule ? openItem('automation', row.rule.id) : openItem('strategy', row.session!.path)),
    });
    return list;
  };

  const filtering = mode !== 'all' || show !== 'all';
  const asked = question?.command === 'stop' ? rows.find((r) => r.key === question.key) : undefined;
  const detailed = rows.find((r) => r.key === detail);
  const failed = failure ? rows.find((r) => r.key === failure.key) : undefined;

  return (
    <div ref={panel} className="flex h-full min-h-0 flex-col" data-testid="run-panel">
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-2">
        <h2 className="text-sm font-semibold text-text">Running</h2>
        <span className="mr-auto text-xs tabular-nums text-text-2" data-testid="run-summary">
          {loading ? 'Loading' : `${active.length} active, ${active.filter((r) => r.live).length} live`}
        </span>
        <Select size="compact" className="w-32" aria-label="Mode" value={mode} onChange={(e) => setMode(e.target.value as RunModeFilter)} data-testid="run-filter-mode">
          <option value="all">All modes</option>
          <option value="live">Live only</option>
          <option value="paper">Paper only</option>
        </Select>
        <Select size="compact" className="w-32" aria-label="Show" value={show} onChange={(e) => setShow(e.target.value as RunShowFilter)} data-testid="run-filter-show">
          <option value="all">Everything</option>
          <option value="active">Active only</option>
        </Select>
        <Button variant="ghost" size="icon" aria-label="Read the runs again" title="Read the runs again" onClick={() => void refresh()}>{icon(RefreshCw)}</Button>
      </div>
      {failure && failed && (
        <div role="alert" className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-1 text-xs text-text" data-testid="run-action-error">
          <CircleAlert size={16} strokeWidth={1.5} className="shrink-0 text-danger" aria-hidden="true" />
          <span className="min-w-0 flex-1 break-words">{failure.text}</span>
          <Button size="compact" onClick={() => request(failed, failure.command)}>Try again</Button>
          <Button size="compact" variant="ghost" onClick={() => setFailure(null)}>Dismiss</Button>
        </div>
      )}
      {notice && (
        <div role="status" className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-1 text-xs text-text" data-testid="run-notice">
          <Info size={16} strokeWidth={1.5} className="shrink-0" aria-hidden="true" />
          <span className="min-w-0 flex-1 break-words">{notice}</span>
          <Button size="compact" variant="ghost" onClick={() => setNotice(null)}>Dismiss</Button>
        </div>
      )}
      <DataGrid
        label="Runs"
        columns={runColumns(shown)}
        rows={shown}
        rowKey={(row) => row.key}
        rowTestId="run-row"
        rowAttributes={(row) => ({ 'data-run': row.key })}
        loading={loading}
        error={error}
        onRetry={() => void refresh()}
        empty={filtering && rows.length > 0
          ? { message: 'Nothing matches these filters.', actionLabel: 'Clear filters', onAction: () => { setMode('all'); setShow('all'); } }
          : { message: 'No strategy session or automation yet.', actionLabel: 'Create an automation', onAction: () => openItem('automation') }}
        actions={actions}
        actionSlots={3}
        onActivate={(row) => setDetail(row.key)}
        detail={(row) => {
          const blocked = row.live && !row.active ? access(row.brokerId).blocked : null;
          const text = row.session
            ? (row.session.state === 'error' && row.session.last_error ? `Failed: ${row.lastAction}` : `Latest: ${row.lastAction}`)
            : row.lastAt ? `Last run ${formatTimestamp(row.lastAt)}: ${row.lastAction}` : row.lastAction;
          return (
            <>
              <p className="truncate" title={text} data-testid="run-last-action">{text}</p>
              {blocked && <p className="truncate" title={blocked}>{blocked}</p>}
            </>
          );
        }}
      />
      {rows.length > 0 && (
        <p className="shrink-0 border-t border-border px-3 py-1 text-xs text-text-3" data-testid="run-footnote">
          Position and P&amp;L are the account&rsquo;s in that symbol at that broker, not what one run made.
        </p>
      )}
      {asked?.session && (
        <StopSessionDialog
          key={asked.key}
          row={asked}
          armed={armed}
          halted={halted}
          onClose={() => setQuestion(null)}
          onConfirm={() => { setQuestion(null); void stop(asked); }}
        />
      )}
      {question?.command === 'on' && (
        <EnableAutomationDialog
          key={question.rule.id}
          rule={question.rule}
          current={rules.find((r) => r.id === question.rule.id)}
          onClose={() => setQuestion(null)}
          onSwitchedOn={() => { setNotice(null); void refresh(); }}
        />
      )}
      {detailed && <RunDetail key={detailed.key} row={detailed} onClose={() => setDetail(null)} />}
      <span className="sr-only" role="status">{[...stopping].map((path) => `Stopping ${sessionName(path)}`).join('. ')}</span>
    </div>
  );
};
