import React, { useEffect, useRef, useState } from 'react';
import { EmptyState, ErrorNotice, Skeleton } from '../app/states';
import { useRovingList } from '../app/useRovingList';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { Select } from '../ui/select';
import { ActivityRow, TargetChip } from './ActivityRow';
import { ACTOR_LABEL, CONTROL_ALL, CONTROL_GROUPS, FETCH_LIMIT, activityToCsv, maskSecrets, type ActivityRowActor } from './activityUtils';
import { DATE_PRESETS, entriesText, type ActivityLogState } from './useActivityLog';

const KINDS = [
  { id: 'strategy', label: 'Strategy' }, { id: 'model', label: 'Model' }, { id: 'dataset', label: 'Dataset' },
  { id: 'automation', label: 'Automation' }, { id: 'order', label: 'Order' }, { id: 'system', label: 'System' },
];

export const ActivityLog: React.FC<{ log: ActivityLogState }> = ({ log }) => {
  const { entries, loaded, error, load, filtered, filters, set, filtersActive, clear, expanded, toggle } = log;
  const [notice, setNotice] = useState<string | null>(null);
  const timer = useRef<number>();
  useEffect(() => () => window.clearTimeout(timer.current), []);
  const flash = (message: string) => {
    window.clearTimeout(timer.current);
    setNotice(message);
    timer.current = window.setTimeout(() => setNotice(null), 4000);
  };
  const list = useRovingList(filtered.map((a) => a.id));

  const exportCsv = () => {
    const blob = new Blob([activityToCsv(filtered)], { type: 'text/csv;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `apex-activity-${new Date().toISOString().slice(0, 19).replace(/[:T]/g, '-')}.csv`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
    flash(`Exported ${entriesText(filtered.length)} as CSV.`);
  };

  const copyJson = async () => {
    try {
      await navigator.clipboard.writeText(JSON.stringify(filtered.map((a) => ({ ...a, summary: maskSecrets(a.summary), details: a.details === null ? null : maskSecrets(a.details) })), null, 2));
      flash(`Copied ${entriesText(filtered.length)} as JSON.`);
    } catch {
      flash('Could not copy: the clipboard is not available.');
    }
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-2">
        <Input size="compact" className="flex-1 basis-48" placeholder="Search activity" aria-label="Search activity" value={filters.query} onChange={(e) => set({ query: e.target.value })} data-testid="activity-search" />
        <Select size="compact" className="w-36" value={filters.preset} onChange={(e) => set({ preset: e.target.value })} aria-label="Filter by date" data-testid="activity-filter-date">
          {DATE_PRESETS.map((p) => <option key={p.id} value={p.id}>{p.label}</option>)}
        </Select>
        <div className="grid basis-full grid-cols-2 gap-2">
          <Select size="compact" value={filters.kind} onChange={(e) => set({ kind: e.target.value })} aria-label="Filter by kind" data-testid="activity-filter-kind">
            <option value="">All kinds</option>
            {KINDS.map((k) => <option key={k.id} value={k.id}>{k.label}</option>)}
          </Select>
          <Select size="compact" value={filters.group} onChange={(e) => set({ group: e.target.value })} aria-label="Filter by change type" title="Control: changes to limits, credentials, the vault, brokers and live trading" data-testid="activity-filter-group">
            <option value="">All changes</option>
            <option value={CONTROL_ALL}>Control (all)</option>
            {CONTROL_GROUPS.map((g) => <option key={g.id} value={g.id}>Control: {g.label}</option>)}
          </Select>
          <Select size="compact" value={filters.actor} onChange={(e) => set({ actor: e.target.value })} aria-label="Filter by actor" data-testid="activity-filter-actor">
            <option value="">All actors</option>
            {(Object.keys(ACTOR_LABEL) as ActivityRowActor[]).map((a) => <option key={a} value={a}>{ACTOR_LABEL[a]}</option>)}
          </Select>
          <Select size="compact" value={filters.status} onChange={(e) => set({ status: e.target.value })} aria-label="Filter by status" data-testid="activity-filter-status">
            <option value="">Any status</option>
            <option value="ok">OK</option>
            <option value="failed">Failed</option>
          </Select>
        </div>
      </div>

      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-2">
        <span className="text-xs tabular-nums text-text-2" data-testid="activity-count">
          {!loaded ? (error ? 'Not read' : 'Reading') : filtered.length === entries.length ? entriesText(entries.length) : `${filtered.length} of ${entriesText(entries.length)}`}
        </span>
        {filters.target && <TargetChip target={filters.target} onClear={() => set({ target: '' })} />}
        {filtersActive && <Button size="compact" variant="ghost" onClick={clear} data-testid="activity-clear-filters">Clear filters</Button>}
        <span className="flex-1" />
        {notice && <span role="status" className="text-xs text-text-2" data-testid="activity-notice">{notice}</span>}
        <Button size="compact" disabled={filtered.length === 0} onClick={exportCsv} data-testid="activity-export-csv">Export CSV</Button>
        <Button size="compact" disabled={filtered.length === 0} onClick={() => void copyJson()} data-testid="activity-copy-json">Copy JSON</Button>
      </div>

      {error && (
        <ErrorNotice onRetry={() => void load()} testId="activity-error" retryTestId="activity-retry">
          {loaded ? `These entries may be out of date: ${error}` : `Could not load activity: ${error}`}
        </ErrorNotice>
      )}
      <div className="min-h-48 flex-1 overflow-y-auto">
        {!loaded && !error && <Skeleton label="Loading activity" lines={6} testId="activity-loading" />}
        {loaded && !error && entries.length === 0 && (
          <EmptyState message="No activity yet. Anything you or the Copilot create, change or delete is recorded here." actionLabel="Check again" onAction={() => void load()} testId="activity-empty" actionTestId="activity-empty-action" />
        )}
        {loaded && entries.length > 0 && filtered.length === 0 && (
          <EmptyState message="Nothing matches these filters." actionLabel="Clear filters" onAction={clear} testId="activity-no-match" actionTestId="activity-no-match-clear" />
        )}
        {filtered.length > 0 && (
          <ul aria-label="Activity entries, newest first">
            {filtered.map((a) => (
              <ActivityRow
                key={a.id}
                entry={a}
                open={Boolean(expanded[a.id])}
                onToggle={() => toggle(a.id)}
                onOnlyTarget={(target) => set({ target })}
                itemProps={list.itemProps(a.id, () => toggle(a.id))}
                active={list.isActive(a.id)}
              />
            ))}
          </ul>
        )}
        {entries.length >= FETCH_LIMIT && (
          <p className="px-3 py-2 text-xs text-text-3" data-testid="activity-truncated">Only the newest 1,000 entries are read. Filters, export and copy cover these.</p>
        )}
      </div>
    </div>
  );
};
