import { expect, type Page } from '@playwright/test';
import type { AutomationDto, StrategySessionInfoDto } from '../src/lib/types';

export function session(patch: Partial<StrategySessionInfoDto> & { path: string }): StrategySessionInfoDto {
  return {
    symbol: 'RELIANCE.NS', timeframe: '1m', broker_id: 'paper', quantity: 1, started_at: new Date().toISOString(), state: 'running',
    held: false, bars_processed: 12, orders_placed: 0, last_error: null,
    recent_logs: ['PAPER session started', 'Quote-sampled 1m bar close 150.2'],
    ...patch,
  };
}

export function automation(patch: Partial<AutomationDto> & { id: string }): AutomationDto {
  const now = new Date().toISOString();
  return {
    name: `Rule ${patch.id}`, kind: 'model_signal', symbol: 'INFY.NS', model_id: 'model_1', interval_secs: 300, quantity: 2,
    threshold: 0.5, broker_id: 'paper', enabled: true, created_at: now, last_run_at: now, last_result: 'no-op: signal=0 prob=0.20 < threshold 0.50',
    orders_today: 0, allow_short: false,
    ...patch,
  };
}

export const runRow = (page: Page, key: string) => page.locator(`[data-testid="run-row"][data-run="${key}"]`);
export const sessionRow = (page: Page, file: string) => runRow(page, `session:strategies/${file}`);
export const automationRow = (page: Page, id: string) => runRow(page, `automation:${id}`);

export async function openRun(page: Page) {
  await page.getByTestId('tab-running').click();
  await expect(page.getByTestId('run-panel')).toBeVisible();
}
