import React from 'react';
import { cn } from '../../lib/cn';
import type { RunState } from '../../lib/runs';
import { StatusLabel } from '../app/StatusLabel';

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

export const StateText: React.FC<{ state: RunState; testId?: string }> = ({ state, testId }) => (
  <StatusLabel tone={state.tone} code={state.code} testId={testId} truncate>{state.label}</StatusLabel>
);
