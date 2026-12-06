import AxeBuilder from '@axe-core/playwright';
import { expect, type Page } from '@playwright/test';

/** Serious and critical WCAG 2.1 A and AA violations of what is on screen. */
export async function violations(page: Page): Promise<string[]> {
  // Entrance transitions are done by then; scanning mid-fade reads colours that never rest.
  await page.waitForTimeout(250);
  const result = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
    .exclude('.monaco-editor').exclude('[data-testid="ticker-tape"]').analyze();
  return result.violations
    .filter((v) => v.impact === 'serious' || v.impact === 'critical')
    .flatMap((v) => v.nodes.map((n) => `${v.id} | ${n.target.join(' ')} | ${n.html.slice(0, 140)}`));
}

/** Hooks into the browser mock for the Trade specs. */
export interface MockOrder {
  id: string;
  symbol: string;
  side: string;
  order_type: string;
  quantity: number;
  price: number | null;
  stop_price: number | null;
  status: string;
  rejection_reason: string | null;
  filled_qty: number;
  avg_price: number;
  created_at: string;
  updated_at: string;
  broker_id: string;
  source: string;
}

export interface MockPosition {
  symbol: string;
  quantity: number;
  avg_price: number;
  side: string;
  pnl: number;
  pnl_pct: number;
  broker_id: string;
  product?: string | null;
  exchange?: string | null;
}

export interface Fault { error?: string; delayMs?: number; times?: number }

type Hooks = Record<string, (...args: unknown[]) => unknown>;

export function order(patch: Partial<MockOrder> & { id: string }): MockOrder {
  const now = new Date().toISOString();
  return {
    symbol: 'RELIANCE.NS', side: 'Buy', order_type: 'Limit', quantity: 10, price: 100, stop_price: null, status: 'Open',
    rejection_reason: null, filled_qty: 0, avg_price: 0, created_at: now, updated_at: now, broker_id: 'paper', source: 'manual',
    ...patch,
  };
}

export function position(patch: Partial<MockPosition> & { symbol: string }): MockPosition {
  return { quantity: 10, avg_price: 140, side: 'Buy', pnl: 102, pnl_pct: 7.29, broker_id: 'paper', ...patch };
}

/** A position at Zerodha, which always names its product and exchange. */
export const held = (patch: Partial<MockPosition> = {}): MockPosition =>
  position({ symbol: 'NHPC.NS', quantity: 5, broker_id: 'zerodha', product: 'MIS', exchange: 'NSE', ...patch });

export const mock = <T = unknown>(page: Page, hook: string, ...args: unknown[]) => page.evaluate(
  ([name, list]) => (window as unknown as { __apexMock: Hooks }).__apexMock[name as string](...(list as unknown[])),
  [hook, args] as const,
) as Promise<T>;

/** Make a backend command fail or take its time, from now on. */
export const fault = (page: Page, cmd: string, value: Fault | null) => page.evaluate(([name, next]) => {
  const target = window as unknown as { __mockFaults?: Record<string, unknown> };
  target.__mockFaults ??= {};
  if (next) target.__mockFaults[name as string] = { ...(next as object) };
  else delete target.__mockFaults[name as string];
}, [cmd, value] as const);

/** The same, in place before the app starts. */
export const faultAtStart = (page: Page, cmd: string, value: Fault) => page.addInitScript(([name, next]) => {
  const target = window as unknown as { __mockFaults?: Record<string, unknown> };
  target.__mockFaults ??= {};
  target.__mockFaults[name as string] = { ...(next as object) };
}, [cmd, value] as const);

export const logCommands = (page: Page) => page.addInitScript(() => {
  (window as unknown as { __ipcLog: unknown[] }).__ipcLog = [];
});

export const calls = <T = Record<string, unknown>>(page: Page, cmd: string) => page.evaluate(
  (name) => ((window as unknown as { __ipcLog?: { cmd: string; args: unknown }[] }).__ipcLog ?? [])
    .filter((entry) => entry.cmd === name).map((entry) => entry.args),
  cmd,
) as Promise<T[]>;

export async function open(page: Page) {
  await page.goto('/');
  await page.waitForLoadState('networkidle');
}

export async function connectZerodha(page: Page) {
  await page.getByTestId('open-connections').click();
  await page.getByTestId('connections-tab-orders').click();
  await page.getByTestId('session-tokens-details').locator('summary').click();
  await page.getByTestId('broker-token-zerodha').fill('session-token');
  await page.getByTestId('broker-connect-zerodha').click();
  await expect(page.getByTestId('broker-card-zerodha')).toContainText(/connected/i, { timeout: 5000 });
  await page.getByTestId('connections-close').click();
}

export async function arm(page: Page) {
  await page.getByTestId('live-arm-toggle').click();
  await page.getByTestId('confirm-accept').click();
  await expect(page.getByTestId('live-arm-toggle')).toContainText('armed');
}
