import React, { useEffect, useState } from 'react';
import { useArtifactStore } from '../../stores/artifactStore';
import { useStrategyStore } from '../../stores/strategyStore';
import { Button } from '../ui/button';
import { Select } from '../ui/select';
import { BacktestRunner } from './BacktestRunner';

/**
 * The backtest as a tile of its own, to keep beside the code. It is the strategy page's Backtests
 * tab with a chooser: the same files, inputs and results.
 */
export const BacktestPanel: React.FC<{ defaultSymbol?: string }> = ({ defaultSymbol }) => {
  const files = useStrategyStore((s) => s.files);
  const activePath = useStrategyStore((s) => s.activePath);
  const loadError = useStrategyStore((s) => s.loadError);
  const [chosen, setChosen] = useState<string | null>(null);
  const changed = useArtifactStore((s) => s.versions.strategy);
  useEffect(() => { void useStrategyStore.getState().sync(); }, [changed]);
  useEffect(() => { if (defaultSymbol) useStrategyStore.getState().follow(defaultSymbol); }, [defaultSymbol]);

  const path = files.some((f) => f.path === chosen) ? chosen : activePath;

  return (
    <div className="h-full overflow-auto bg-surface p-4 text-text">
      <h2 className="mb-3 text-sm font-semibold">Backtest a strategy</h2>
      {loadError && (
        <div role="alert" className="mb-3 flex flex-wrap items-center gap-2 text-sm text-danger">
          <span className="min-w-0 flex-1 break-words">Could not load strategy files: {loadError}</span>
          <Button size="compact" onClick={() => void useStrategyStore.getState().sync()}>Try again</Button>
        </div>
      )}
      <BacktestRunner
        path={path}
        picker={
          <label className="flex min-w-0 flex-col gap-1 text-xs font-medium text-text-2">Strategy
            <Select size="compact" value={path ?? ''} onChange={(e) => setChosen(e.target.value)} data-testid="backtest-strategy-select">
              {files.map((f) => <option key={f.path} value={f.path}>{f.name}</option>)}
              {files.length === 0 && <option value="">No strategy files</option>}
            </Select>
          </label>
        }
      />
    </div>
  );
};
