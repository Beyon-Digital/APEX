import React from 'react';
import { Circle, CircleCheck, CircleHelp, CirclePlay } from 'lucide-react';
import { cn } from '../../lib/cn';
import type { Stage, StageId, StageStatus } from '../../lib/strategyThread';
import type { StrategyTab } from '../../stores/strategyStore';
import { Button } from '../ui/button';

const ICONS: Record<StageStatus, { icon: typeof Circle; className: string }> = {
  recorded: { icon: CircleCheck, className: 'text-success' },
  running: { icon: CirclePlay, className: 'text-accent' },
  none: { icon: Circle, className: 'text-text-3' },
  unknown: { icon: CircleHelp, className: 'text-text-3' },
};

const OPENS: Record<StageId, StrategyTab> = { draft: 'code', backtested: 'backtests', paper: 'runs', live: 'runs' };

/** Draft, backtested, paper, live: what is recorded of each, and the way to its tab. */
export const StrategyThread: React.FC<{ stages: Stage[]; onOpen: (tab: StrategyTab) => void }> = ({ stages, onOpen }) => (
  <div className="shrink-0 border-b border-border" data-testid="strategy-thread">
    <ol className="flex flex-wrap" aria-label="Stages of this strategy">
      {stages.map((stage) => {
        const { icon: Icon, className } = ICONS[stage.status];
        return (
          <li key={stage.id} className="flex min-w-32 flex-1">
            <Button
              variant="ghost"
              className="h-auto w-full flex-col items-start justify-start gap-0 whitespace-normal rounded-none px-3 py-2 text-left"
              onClick={() => onOpen(OPENS[stage.id])}
              data-testid={`stage-${stage.id}`}
              data-status={stage.status}
            >
              <span className="flex items-center gap-2 text-sm font-medium text-text">
                <Icon size={16} strokeWidth={1.5} aria-hidden="true" className={cn('shrink-0', className)} />
                {stage.label}
              </span>
              <span className="text-xs font-normal tabular-nums text-text-2">{stage.text}</span>
            </Button>
          </li>
        );
      })}
    </ol>
    <p className="px-4 pb-2 text-xs text-text-3">APEX records no promotion or approval: a live run does not require a backtest or a paper run.</p>
  </div>
);
