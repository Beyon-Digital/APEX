import React from 'react';
import { backtestInputError, backtestKey, isDirty, NO_BACKTEST, TIMEFRAMES, useStrategyStore } from '../../stores/strategyStore';
import { cn } from '../../lib/cn';
import { SymbolField } from '../common/SymbolField';
import { Button } from '../ui/button';
import { fieldVariants } from '../ui/fieldStyles';
import { Input } from '../ui/input';
import { Select } from '../ui/select';
import { BacktestResults } from './BacktestResults';

const label = 'flex min-w-0 flex-col gap-1 text-xs font-medium text-text-2';

interface Props {
  path: string | null;
  /** A strategy chooser, where the surroundings do not already say which one. */
  picker?: React.ReactNode;
}

/** The one backtest in the app: its inputs, the way to run it and its results. */
export const BacktestRunner: React.FC<Props> = ({ path, picker }) => {
  const file = useStrategyStore((s) => s.files.find((f) => f.path === path));
  const disk = useStrategyStore((s) => s.disk);
  const status = useStrategyStore((s) => s.status);
  const loadError = useStrategyStore((s) => s.loadError);
  const inputs = useStrategyStore((s) => s.inputs);
  const state = useStrategyStore((s) => (path ? s.backtests[path] : undefined) ?? NO_BACKTEST);
  const { setInputs, backtest } = useStrategyStore.getState();
  const dirty = file ? isDirty({ disk }, file) : false;

  const invalid = status === 'idle' || status === 'loading' ? 'Loading strategies…'
    : status === 'failed' ? loadError
      : !file ? 'Create a strategy first.'
        : backtestInputError(inputs);
  const blocked = Boolean(invalid) || state.busy;
  const stale = state.result && file && state.key !== backtestKey(file.content, inputs);
  const ofSaved = stale && dirty && state.key === backtestKey(disk[file.path] ?? '', inputs);
  const number = (value: string) => (value === '' ? Number.NaN : Number(value));
  const shownNumber = (value: number) => (Number.isNaN(value) ? '' : value);

  return (
    <div className="flex flex-col gap-4" data-testid="backtest-panel">
      <form
        className="flex flex-col gap-3"
        onSubmit={(event) => { event.preventDefault(); if (path && !blocked) void backtest(path, true); }}
      >
        <div className="grid grid-cols-2 gap-3 md:grid-cols-4">
          {picker}
          <label className={label}>Symbol
            <SymbolField value={inputs.symbol} onChange={(symbol) => setInputs({ symbol })} placeholder="e.g. BTC-USD" className={fieldVariants({ size: 'compact' })} testId="backtest-symbol" />
          </label>
          <label className={label}>Timeframe
            <Select size="compact" value={inputs.timeframe} onChange={(e) => setInputs({ timeframe: e.target.value })} data-testid="backtest-timeframe">
              {TIMEFRAMES.map((t) => <option key={t} value={t}>{t}</option>)}
            </Select>
          </label>
          <label className={label}>From
            <Input size="compact" type="date" value={inputs.from} onChange={(e) => setInputs({ from: e.target.value })} data-testid="backtest-from" />
          </label>
          <label className={label}>To
            <Input size="compact" type="date" value={inputs.to} onChange={(e) => setInputs({ to: e.target.value })} data-testid="backtest-to" />
          </label>
          <label className={label}>Trade size
            <Input size="compact" type="number" min="0" step="any" className="tabular-nums" value={shownNumber(inputs.quantity)} onChange={(e) => setInputs({ quantity: number(e.target.value) })} data-testid="backtest-quantity" />
          </label>
          <label className={label}>Initial capital
            <Input size="compact" type="number" min="0" step="any" className="tabular-nums" value={shownNumber(inputs.capital)} onChange={(e) => setInputs({ capital: number(e.target.value) })} data-testid="backtest-capital" />
          </label>
          <label className={label}>Commission, basis points
            <Input size="compact" type="number" min="0" step="any" className="tabular-nums" value={shownNumber(inputs.commissionBps)} onChange={(e) => setInputs({ commissionBps: number(e.target.value) })} data-testid="backtest-commission" />
          </label>
          <label className={label}>Slippage, basis points
            <Input size="compact" type="number" min="0" step="any" className="tabular-nums" value={shownNumber(inputs.slippageBps)} onChange={(e) => setInputs({ slippageBps: number(e.target.value) })} data-testid="backtest-slippage" />
          </label>
          {/* Two columns wide: the longer choice is cut off in one where text is drawn wider. */}
          <label className={cn(label, 'col-span-2')}>Positions
            <Select size="compact" value={inputs.allowShort ? 'long-short' : 'long'} onChange={(e) => setInputs({ allowShort: e.target.value === 'long-short' })} data-testid="backtest-positions">
              <option value="long">Long or flat</option>
              <option value="long-short">Long, short or flat</option>
            </Select>
          </label>
        </div>
        <div className="flex flex-wrap items-center gap-3">
          <Button type="submit" size="compact" variant="primary" disabled={blocked} data-testid="backtest-run">
            {state.busy ? 'Running backtest…' : dirty ? 'Save and run backtest' : 'Run backtest'}
          </Button>
          {dirty && (
            <Button size="compact" disabled={blocked} onClick={() => { if (path) void backtest(path, false); }} data-testid="backtest-run-saved">
              Run saved version
            </Button>
          )}
          {invalid
            ? <p className="text-xs text-text-2" data-testid="backtest-validation">{invalid}</p>
            : <p className="text-xs text-text-3">A simulation. Places no orders.</p>}
        </div>
      </form>
      {state.error && <p role="alert" className="break-words text-sm text-danger" data-testid="backtest-error">{state.error}</p>}
      {!state.result && !state.error && <p className="text-sm text-text-2" data-testid="backtest-empty">No result yet. Run a backtest to see its equity curve and trades.</p>}
      {stale && (
        <p className="text-sm text-text-2" role="status" data-testid="backtest-stale">
          {ofSaved ? 'These results are of the saved file, without your unsaved edits.' : 'Inputs or code changed since this run: these results are from the previous run.'}
        </p>
      )}
      {state.result && <BacktestResults result={state.result} />}
    </div>
  );
};
