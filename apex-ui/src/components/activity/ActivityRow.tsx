import React from 'react';
import { ChevronDown, ChevronRight, CircleAlert, CircleCheck, TriangleAlert, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { formatTimestamp } from '../../lib/format';
import type { ActivityDto } from '../../lib/types';
import { openItem } from '../../stores/navStore';
import type { NavKind } from '../../stores/navStore';
import { Button } from '../ui/button';
import { ACTOR_LABEL, actionLabel, formatDetails, maskSecrets } from './activityUtils';

const NAV_KINDS: Record<string, NavKind> = { strategy: 'strategy', model: 'model', automation: 'automation', dataset: 'dataset' };
const link = 'h-6 w-auto max-w-full justify-start px-1 text-xs';

/** Who did it, in words. Changes made outside APEX are marked, since APEX did not make them. */
const Actor: React.FC<{ actor: ActivityDto['actor'] }> = ({ actor }) => (
  <span
    className={cn('inline-flex shrink-0 items-center gap-1 rounded border px-1 text-xs leading-4', actor === 'external' ? 'border-danger text-text' : 'border-border-strong text-text-2')}
    data-testid="activity-actor"
  >
    {actor === 'external' && <TriangleAlert size={16} strokeWidth={1.5} className="text-danger" aria-hidden="true" />}
    {ACTOR_LABEL[actor]}
  </span>
);

interface Props {
  entry: ActivityDto;
  open: boolean;
  onToggle: () => void;
  onOnlyTarget: (target: string) => void;
  /** Keyboard path: what makes this entry one stop in the list. */
  itemProps: React.LiHTMLAttributes<HTMLLIElement> & { ref: (element: HTMLElement | null) => void };
  active: boolean;
}

export const ActivityRow: React.FC<Props> = ({ entry: a, open, onToggle, onOnlyTarget, itemProps, active }) => {
  const nav = NAV_KINDS[a.kind];
  const tab = active ? 0 : -1;
  const owner = a.kind === 'model' ? "model's" : a.kind === 'system' || a.kind === 'order' ? "item's" : `${a.kind}'s`;
  return (
    <li
      {...itemProps}
      data-testid="activity-row" data-actor={a.actor} data-ok={a.ok} data-kind={a.kind}
      className={cn('flex gap-2 border-b border-border px-3 py-2 focus-visible:-outline-offset-2', !a.ok && 'border-l-2 border-l-danger bg-surface-2')}
    >
      <Button variant="ghost" size="row" tabIndex={tab} aria-expanded={open} aria-label={open ? 'Hide details' : 'Show details'} title={open ? 'Hide details' : 'Show details'} onClick={onToggle} data-testid="activity-row-toggle">
        {open ? <ChevronDown size={16} strokeWidth={1.5} aria-hidden="true" /> : <ChevronRight size={16} strokeWidth={1.5} aria-hidden="true" />}
      </Button>
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <span className="text-sm font-medium" data-testid="activity-action">{actionLabel(a.action)}</span>
          <span className="inline-flex items-center" data-testid="activity-status">
            {a.ok ? <CircleCheck size={16} strokeWidth={1.5} className="text-success" aria-hidden="true" /> : <CircleAlert size={16} strokeWidth={1.5} className="text-danger" aria-hidden="true" />}
            <span className="sr-only">{a.ok ? 'ok' : 'failed'}</span>
          </span>
          {!a.ok && <span aria-hidden="true" className="inline-block text-xs font-semibold text-danger first-letter:capitalize" title="This attempt did not succeed" data-testid="activity-failed-badge">failed attempt</span>}
          <Actor actor={a.actor} />
          <time className="text-xs tabular-nums text-text-3" dateTime={a.ts} title={a.ts} data-testid="activity-time">{formatTimestamp(a.ts)}</time>
        </div>
        <p className={cn('break-words text-sm', a.ok ? 'text-text-2' : 'text-danger')} data-testid="activity-summary">{maskSecrets(a.summary)}</p>
        {!a.ok && a.details && <p className="break-words text-xs text-danger" data-testid="activity-error-preview">{maskSecrets(a.details.split('\n')[0]).slice(0, 240)}</p>}
        <div className="flex flex-wrap items-center gap-x-2 text-xs text-text-3">
          {nav && a.target_id ? (
            <Button variant="ghost" tabIndex={tab} className={cn(link, 'text-accent hover:text-accent')} title={`Open ${a.kind}`} onClick={() => openItem(nav, a.target_id)} data-testid="activity-target">
              <span className="truncate">{a.kind}: {a.target_id}</span>
            </Button>
          ) : (
            <span className="min-w-0 break-all px-1 leading-6" data-testid="activity-target-plain">{a.target_id ? `${a.kind}: ${a.target_id}` : a.kind}</span>
          )}
          {a.target_id && (
            <Button variant="ghost" tabIndex={tab} className={link} onClick={() => onOnlyTarget(a.target_id)} data-testid="activity-only-target">
              <span className="truncate">Show only this {owner} activity</span>
            </Button>
          )}
        </div>
        {open && (
          <pre className="mt-1 max-h-64 overflow-auto whitespace-pre-wrap break-words rounded border border-border bg-bg p-2 font-mono text-xs text-text-2" tabIndex={0} role="region" aria-label="Entry details" data-testid="activity-details">
            {`id: ${a.id}\ntime: ${a.ts}\naction: ${a.action}\ntarget: ${a.kind} ${a.target_id}\nstatus: ${a.ok ? 'ok' : 'failed'}\n\n${a.details ? formatDetails(a.details) : '(no further details)'}`}
          </pre>
        )}
      </div>
    </li>
  );
};

/** The target the list is narrowed to, with the way back. */
export const TargetChip: React.FC<{ target: string; onClear: () => void }> = ({ target, onClear }) => (
  <span className="inline-flex max-w-full items-center gap-1 rounded border border-border-strong pl-2 text-xs text-text" data-testid="activity-target-chip">
    <span className="truncate">only {target}</span>
    <Button variant="ghost" size="row" aria-label="Show all activity" title="Show all activity" onClick={onClear} data-testid="activity-target-clear">
      <X size={16} strokeWidth={1.5} aria-hidden="true" />
    </Button>
  </span>
);
