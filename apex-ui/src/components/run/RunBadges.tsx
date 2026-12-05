import React from 'react';
import { CircleAlert, CircleCheck, CircleMinus } from 'lucide-react';
import { cn } from '../../lib/cn';
import type { RunState, RunTone } from '../../lib/runs';

/** Whether a run reaches a real market, in a word and a frame. */
export const ModeBadge: React.FC<{ live: boolean }> = ({ live }) => (
  <span
    data-testid="run-mode"
    data-mode={live ? 'live' : 'paper'}
    className={cn('inline-block shrink-0 rounded border px-1 text-xs leading-4', live ? 'border-danger font-semibold text-danger' : 'border-border-strong text-text-2')}
  >
    {live ? 'Live' : 'Paper'}
  </span>
);

const ICONS: Record<RunTone, { icon: typeof CircleCheck; className: string }> = {
  ok: { icon: CircleCheck, className: 'text-success' },
  attention: { icon: CircleAlert, className: 'text-text-2' },
  bad: { icon: CircleAlert, className: 'text-danger' },
  off: { icon: CircleMinus, className: 'text-text-3' },
};

export const StateText: React.FC<{ state: RunState; testId?: string }> = ({ state, testId }) => {
  const { icon: Icon, className } = ICONS[state.tone];
  return (
    <span className="inline-flex max-w-full items-center gap-1 align-middle" data-testid={testId} data-state={state.code}>
      <Icon size={16} strokeWidth={1.5} aria-hidden="true" className={cn('shrink-0', className)} />
      <span className={cn('truncate', state.tone === 'bad' && 'text-danger', state.tone === 'off' && 'text-text-3')}>{state.label}</span>
    </span>
  );
};
