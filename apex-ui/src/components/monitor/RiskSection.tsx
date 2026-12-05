import React, { useEffect, useRef, useState } from 'react';
import { usePolled } from '../../hooks/usePolled';
import { formatPrice, formatQuantity } from '../../lib/format';
import { getAppSettings, getLiveStatus, getRiskStatus } from '../../lib/tauri';
import { useLiveStore } from '../../stores/liveStore';
import { useRiskStore } from '../../stores/riskStore';
import { useUiStore } from '../../stores/uiStore';
import { StatusLabel } from '../app/StatusLabel';
import { ErrorNotice, Skeleton } from '../app/states';
import { PnlValue } from '../common/PnlValue';
import { Button } from '../ui/button';
import { Fact } from './Fact';
import { ResetHaltDialog } from './ResetHaltDialog';

const POLL_MS = 5000;
const SETTINGS_POLL_MS = 30_000;

async function readRisk() {
  const status = await getRiskStatus();
  if (typeof status?.session_pnl !== 'number') throw new Error('The app did not report the risk status.');
  return status;
}

async function readLive() {
  const status = await getLiveStatus();
  if (typeof status?.armed !== 'boolean') throw new Error('The app did not report the live safeguards.');
  return status;
}

async function readSavedLimits() {
  const settings = await getAppSettings();
  if (typeof settings?.risk?.max_order_value !== 'number') throw new Error('The app did not report the saved limits.');
  return settings.risk;
}

/** The risk engine's halt and limits, and the safeguards on live orders. Only what has been read is shown. */
export const RiskSection: React.FC = () => {
  const risk = useRiskStore((s) => s.status);
  const live = useLiveStore((s) => s.status);
  const riskRead = usePolled(readRisk, POLL_MS, useRiskStore.getState().setStatus);
  const liveRead = usePolled(readLive, POLL_MS, useLiveStore.getState().setStatus);
  const saved = usePolled(readSavedLimits, SETTINGS_POLL_MS);
  const [asking, setAsking] = useState(false);
  const heading = useRef<HTMLHeadingElement>(null);
  const focusTimer = useRef<number>();
  useEffect(() => () => window.clearTimeout(focusTimer.current), []);

  return (
    <section aria-labelledby="risk-title" data-testid="health-risk-panel">
      <h3 id="risk-title" ref={heading} tabIndex={-1} className="text-sm font-semibold">Risk and trading halt</h3>
      {riskRead.error && (
        <ErrorNotice onRetry={() => void riskRead.refresh()} testId="risk-error" retryTestId="risk-retry" className="px-0">
          {riskRead.data ? `These risk figures may be out of date: ${riskRead.error}` : `Could not read the risk status: ${riskRead.error}`}
        </ErrorNotice>
      )}
      {!riskRead.data && !riskRead.error && <Skeleton label="Reading the risk status" testId="risk-loading" className="px-0" />}
      {riskRead.data && (
        <>
          <div className="mt-2 flex flex-wrap items-center gap-3">
            <div className="min-w-0 flex-1 basis-48 text-sm">
              <p data-testid="health-risk-state">
                <StatusLabel tone={risk.is_halted ? 'bad' : 'ok'}>{risk.is_halted ? 'Trading halted' : 'Trading allowed by the risk engine'}</StatusLabel>
              </p>
              {risk.is_halted && <p className="break-words text-text-2" data-testid="health-risk-reason">{risk.halt_reason ?? 'No reason was reported.'}</p>}
            </div>
            <Button variant="destructive" size="compact" disabled={!risk.is_halted} title={risk.is_halted ? undefined : 'Trading is not halted.'} onClick={() => setAsking(true)} data-testid="health-reset-halt">
              Reset halt
            </Button>
          </div>
          <dl className="mt-2">
            <Fact label="Session P&L"><PnlValue value={risk.session_pnl} className="text-sm" /></Fact>
            <Fact
              label="Max daily loss"
              testId="health-risk-max-loss"
              hint={saved.data && saved.data.max_daily_loss !== risk.max_daily_loss ? `The saved setting is ${formatPrice(saved.data.max_daily_loss)}. It applies after APEX restarts.` : undefined}
            >
              {formatPrice(risk.max_daily_loss)}
            </Fact>
            <Fact
              label="Max order value"
              testId="health-risk-max-order"
              hint={saved.error ? `Could not read the saved setting: ${saved.error}` : 'The saved setting. The risk engine reads it when APEX starts and does not report the value in force.'}
            >
              {saved.data ? formatPrice(saved.data.max_order_value) : saved.error ? 'Not known' : 'Reading'}
            </Fact>
          </dl>
        </>
      )}

      <h4 className="mt-4 text-sm font-medium">Live order safeguards</h4>
      {liveRead.error && (
        <ErrorNotice onRetry={() => void liveRead.refresh()} testId="live-error" retryTestId="live-retry" className="px-0">
          {liveRead.data ? `These safeguards may be out of date: ${liveRead.error}` : `Could not read the live safeguards: ${liveRead.error}`}
        </ErrorNotice>
      )}
      {!liveRead.data && !liveRead.error && <Skeleton label="Reading the live safeguards" lines={3} testId="live-loading" className="px-0" />}
      {liveRead.data && (
        <dl>
          <Fact label="Live trading" testId="health-live-state">
            <StatusLabel tone={live.armed ? 'attention' : 'off'}>{live.armed ? 'Armed' : 'Off'}</StatusLabel>
          </Fact>
          <Fact label="Live orders today" testId="health-live-orders">{live.orders_today} of {live.max_orders_per_day}</Fact>
          <Fact label="Max quantity per live order" testId="health-live-qty">{formatQuantity(live.max_qty_per_order)}</Fact>
        </dl>
      )}
      <div className="mt-3 flex flex-wrap items-center gap-3">
        <Button size="compact" onClick={() => useUiStore.getState().openSettings('trading')} data-testid="health-limits-change">Change limits in settings</Button>
        <p className="min-w-0 flex-1 basis-48 text-xs text-text-3">The engine&rsquo;s position limits are not reported to this screen.</p>
      </div>

      <ResetHaltDialog
        open={asking}
        onOpenChange={setAsking}
        // The button pressed is disabled once the halt is gone: focus goes to the section.
        onReset={() => { focusTimer.current = window.setTimeout(() => heading.current?.focus(), 50); }}
      />
    </section>
  );
};
