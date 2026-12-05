import React, { useEffect, useRef } from 'react';
import { TriangleAlert } from 'lucide-react';
import { createChart } from 'lightweight-charts';
import type { IChartApi, UTCTimestamp } from 'lightweight-charts';
import { chartTheme, useThemeTick, withAlpha } from '../../lib/chartTheme';
import { cn } from '../../lib/cn';
import { formatPct, formatPnl, formatPrice, formatProfitFactor, formatQuantity } from '../../lib/format';
import type { StrategyBacktestResultDto } from '../../lib/types';

function toTs(time: string): UTCTimestamp {
  return Math.floor(new Date(time).getTime() / 1000) as UTCTimestamp;
}

/** Chart chrome resolved from the active theme at mount. */
function chartOpts() {
  const t = chartTheme();
  return {
    layout: { background: { color: 'transparent' }, textColor: t.textMuted, fontSize: 12 },
    grid: { vertLines: { color: withAlpha(t.textMuted, 10) }, horzLines: { color: withAlpha(t.textMuted, 10) } },
    timeScale: { borderColor: t.border },
    rightPriceScale: { borderColor: t.border },
    localization: { locale: 'en-US' },
  } as const;
}

const EquityChart: React.FC<{ result: StrategyBacktestResultDto }> = ({ result }) => {
  const eqRef = useRef<HTMLDivElement>(null);
  const ddRef = useRef<HTMLDivElement>(null);
  const themeTick = useThemeTick();

  useEffect(() => {
    if (!eqRef.current || !ddRef.current || result.equity_curve.length === 0) return;
    const t = chartTheme();
    const equity = eqRef.current;
    const drawdown = ddRef.current;
    const eqChart: IChartApi = createChart(equity, { ...chartOpts(), width: equity.clientWidth, height: 170 });
    const ddChart: IChartApi = createChart(drawdown, { ...chartOpts(), width: drawdown.clientWidth, height: 90 });
    const resize = () => {
      if (equity.clientWidth > 0) eqChart.applyOptions({ width: equity.clientWidth });
      if (drawdown.clientWidth > 0) ddChart.applyOptions({ width: drawdown.clientWidth });
    };
    const observer = new ResizeObserver(resize);
    observer.observe(equity);
    observer.observe(drawdown);
    const eq = eqChart.addLineSeries({ color: t.accent, lineWidth: 2 });
    const dd = ddChart.addAreaSeries({ lineColor: t.bear, topColor: withAlpha(t.bear, 15), bottomColor: withAlpha(t.bear, 45), lineWidth: 1 });
    eq.setData(result.equity_curve.map((p) => ({ time: toTs(p.time), value: p.equity })));
    dd.setData(result.equity_curve.map((p) => ({ time: toTs(p.time), value: -Math.abs(p.drawdown) * 100 })));
    eqChart.timeScale().fitContent();
    ddChart.timeScale().fitContent();
    return () => {
      observer.disconnect();
      eqChart.remove();
      ddChart.remove();
    };
  }, [result, themeTick]);

  return (
    <div className="flex flex-col gap-1">
      <h4 className="text-xs text-text-2">Equity</h4>
      <div ref={eqRef} className="min-w-0 overflow-hidden" data-testid="backtest-equity-chart" />
      <h4 className="text-xs text-text-2">Drawdown, %</h4>
      <div ref={ddRef} className="min-w-0 overflow-hidden" data-testid="backtest-drawdown-chart" />
    </div>
  );
};

const tone = (value: number) => (value > 0 ? 'text-success' : value < 0 ? 'text-danger' : 'text-text');

/** A figure the run does not define is said to be so, never shown as zero. */
const defined = (value: number | null, show: (value: number) => string) => (value === null ? 'Not defined' : show(value));

/** What the reader has to know about the figures: what to be careful of, then what was assumed. */
const Caveats: React.FC<{ simulation: StrategyBacktestResultDto['simulation'] }> = ({ simulation }) => (
  <>
    {simulation.warnings.length > 0 && (
      <div data-testid="backtest-warnings">
        <h4 className="mb-1 flex items-center gap-2 text-sm font-semibold">
          <TriangleAlert className="h-4 w-4 shrink-0 text-text-2" strokeWidth={1.5} aria-hidden="true" />
          Read these figures with care
        </h4>
        <ul className="flex flex-col gap-1 text-xs text-text">
          {simulation.warnings.map((warning) => <li key={warning} className="max-w-reading break-words">{warning}</li>)}
        </ul>
      </div>
    )}
    <div data-testid="backtest-assumptions">
      <h4 className="mb-2 text-sm font-semibold">Assumptions</h4>
      <dl className="flex flex-col gap-2 text-xs">
        {simulation.assumptions.map((assumption) => (
          <div key={assumption.id} className="min-w-0" data-testid={`backtest-assumption-${assumption.id}`}>
            <dt className="font-medium text-text-2">{assumption.label}</dt>
            <dd className="max-w-reading break-words">{assumption.text}</dd>
          </div>
        ))}
      </dl>
    </div>
  </>
);

/** Everything one backtest returned. */
export const BacktestResults: React.FC<{ result: StrategyBacktestResultDto }> = ({ result }) => {
  const m = result.metrics;
  const open = result.simulation.open_position;
  const price = (value: number) => formatPrice(value, result.symbol);
  const annualised = m.annualized_return_pct;
  const metrics: { label: string; value: string; className?: string; testId?: string }[] = [
    { label: 'Return', value: formatPct(m.total_return_pct), className: tone(m.total_return_pct), testId: 'backtest-total-return' },
    { label: 'Annualised return', value: defined(annualised, formatPct), className: tone(annualised ?? 0), testId: 'backtest-annualised' },
    { label: 'Sharpe ratio', value: defined(m.sharpe_ratio, (v) => v.toFixed(2)), testId: 'backtest-sharpe' },
    { label: 'Largest drawdown', value: `${m.max_drawdown_pct.toFixed(2)}%` },
    { label: 'Closed trades', value: `${m.total_trades}` },
    { label: 'Win rate', value: `${m.win_rate.toFixed(1)}%` },
    { label: 'Profit factor', value: formatProfitFactor(m.profit_factor, m.winning_trades, m.losing_trades) },
    { label: 'Average trade', value: formatPnl(m.avg_trade_pnl), className: tone(m.avg_trade_pnl) },
    { label: 'Final equity', value: price(m.final_equity), testId: 'backtest-final-equity' },
    { label: 'Bars', value: `${result.bars_analyzed}` },
  ];
  const closed = result.trades.filter((trade) => trade.exit_time !== null);

  return (
    <div className="flex flex-col gap-4" data-testid="backtest-results">
      <p className="text-sm text-text-2" data-testid="backtest-meta">
        <span className="mr-2 inline-block rounded-full border border-border-strong px-2 text-xs font-medium text-text" data-testid="backtest-simulated">Simulation</span>
        <span className="font-medium text-text">{result.strategy_name}</span> on {result.symbol}, {result.timeframe} bars. {result.inferred_strategy}.
        {' '}<span data-testid="backtest-trade-count">{m.total_trades} closed trades</span>.
      </p>
      <dl className="grid grid-cols-2 gap-3 border-y border-border py-3 md:grid-cols-5" data-testid="backtest-metrics">
        {metrics.map((metric) => (
          <div key={metric.label} className="min-w-0">
            <dt className="text-xs text-text-2">{metric.label}</dt>
            <dd className={cn('break-words text-sm font-medium tabular-nums', metric.className)} data-testid={metric.testId}>{metric.value}</dd>
          </div>
        ))}
      </dl>
      {open && (
        <p className="max-w-reading text-sm" data-testid="backtest-open-position">
          Still open at the end: {open.side === 'Buy' ? 'Long' : 'Short'} {formatQuantity(open.quantity)} from {price(open.entry_price)}, valued at {price(open.mark_price)},{' '}
          <span className={cn('tabular-nums', tone(open.unrealized_pnl))}>{formatPnl(open.unrealized_pnl)}</span> unrealised. It is not counted as a trade.
        </p>
      )}
      <Caveats simulation={result.simulation} />
      <EquityChart result={result} />
      <div data-testid="backtest-trades">
        <h4 className="mb-1 text-sm font-semibold">Closed trades ({closed.length})</h4>
        {closed.length === 0 ? <p className="text-sm text-text-2">No trade was closed in this run.</p> : (
          <div className="max-h-56 overflow-auto" tabIndex={0} role="region" aria-label="Closed trades">
            <table className="w-full text-xs tabular-nums">
              <thead className="sticky top-0 bg-surface text-text-2">
                <tr>
                  {['Exit side', 'Entry', 'Entry price', 'Exit', 'Exit price', 'Quantity', 'Profit and loss'].map((head, i) => (
                    <th key={head} scope="col" className={cn('h-7 border-b border-border px-2 font-medium', [2, 4, 5, 6].includes(i) ? 'text-right' : 'text-left')}>{head}</th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {closed.map((trade, i) => (
                  <tr key={i}>
                    <td className="h-7 border-b border-border px-2">{trade.side}</td>
                    <td className="border-b border-border px-2">{trade.entry_time.slice(0, 10)}</td>
                    <td className="border-b border-border px-2 text-right">{price(trade.entry_price)}</td>
                    <td className="border-b border-border px-2">{trade.exit_time?.slice(0, 10) ?? '—'}</td>
                    <td className="border-b border-border px-2 text-right">{trade.exit_price === null ? '—' : price(trade.exit_price)}</td>
                    <td className="border-b border-border px-2 text-right">{formatQuantity(trade.quantity)}</td>
                    <td className={cn('border-b border-border px-2 text-right', tone(trade.pnl))}>{trade.pnl > 0 ? '+' : ''}{trade.pnl.toFixed(2)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
      {result.notes.length > 0 && (
        <ul className="flex flex-col gap-1 text-xs text-text-2" data-testid="backtest-notes">
          {result.notes.map((note) => <li key={note} className="max-w-reading break-words">{note}</li>)}
          <li>Run fingerprint {result.simulation.journal_hash.slice(0, 16)}.</li>
        </ul>
      )}
    </div>
  );
};
