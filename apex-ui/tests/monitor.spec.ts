import { expect, test, type Page } from '@playwright/test';
import { groupOrderEvents } from '../src/components/audit/auditUtils';
import type { OrderEventDto, SystemHealthDto } from '../src/lib/types';
import { session } from './runHelpers';

/**
 * The Monitor area: activity, order audit timelines, the integrity check, risk limits and the
 * trading halt, and system and adapter health. Every data view has a loading, an empty and an error
 * state, and a keyboard path. Web mode: the mock backend answers.
 */

type Fault = { error?: string; delayMs?: number; times?: number };

const fault = (page: Page, cmd: string, value: Fault) =>
  page.evaluate(([c, v]) => {
    const w = window as unknown as { __mockFaults?: Record<string, Fault> };
    (w.__mockFaults ??= {})[c as string] = v as Fault;
  }, [cmd, value] as const);

const heal = (page: Page, cmd: string) =>
  page.evaluate((c) => { delete (window as unknown as { __mockFaults?: Record<string, Fault> }).__mockFaults?.[c]; }, cmd);

const mock = <T = unknown>(page: Page, name: string, ...args: unknown[]) =>
  page.evaluate(([n, a]) => ((window as unknown as { __apexMock: Record<string, (...x: unknown[]) => unknown> }).__apexMock[n as string])(...(a as unknown[])), [name, args] as const) as Promise<T>;

const orderEvent = (page: Page, orderId: string, event: string, data: Record<string, unknown> = {}) =>
  page.evaluate(([o, e, d]) => {
    const w = window as unknown as { __apexMock: { ledger: { orderEvent: (...x: unknown[]) => unknown } } };
    w.__apexMock.ledger.orderEvent(o, 'zerodha', e, 'user', null, d);
  }, [orderId, event, data] as const);

const api = <T = unknown>(page: Page, fn: string, ...args: unknown[]) =>
  page.evaluate(async ([name, a]) => {
    const path = '/src/lib/tauri.ts';
    const mod = await import(/* @vite-ignore */ path) as Record<string, (...x: unknown[]) => Promise<unknown>>;
    return mod[name as string](...(a as unknown[]));
  }, [fn, args] as const) as Promise<T>;

const log = (page: Page) => page.addInitScript(() => { (window as unknown as { __ipcLog: unknown[] }).__ipcLog = []; });
const calls = (page: Page) => page.evaluate(() => (window as unknown as { __ipcLog: { cmd: string }[] }).__ipcLog.map((c) => c.cmd));

async function start(page: Page) {
  await page.goto('/');
  await page.waitForLoadState('networkidle');
}

async function openActivity(page: Page) {
  await page.getByTestId('tab-activity').click();
  await expect(page.getByTestId('activity-panel')).toBeVisible();
}

async function openHealth(page: Page) {
  await page.getByTestId('tab-health').click();
  await expect(page.getByTestId('health-monitor')).toBeVisible();
}

const record = (page: Page, summary: string, ok = true, details: string | null = null) =>
  mock(page, 'recordActivity', 'user', 'model.train', 'model', `m-${summary}`, summary, ok, details);

test.describe('Activity', () => {
  test('shows a skeleton until the log answers', async ({ page }) => {
    await start(page);
    await fault(page, 'list_activity', { delayMs: 1500 });
    await openActivity(page);
    await expect(page.getByTestId('activity-loading')).toBeVisible();
    await expect(page.getByTestId('activity-empty')).toBeVisible();
    await expect(page.getByTestId('activity-loading')).toHaveCount(0);
  });

  test('an empty log says so and offers to read it again', async ({ page }) => {
    await log(page);
    await start(page);
    await openActivity(page);
    await expect(page.getByTestId('activity-empty')).toContainText('No activity yet.');
    const before = (await calls(page)).filter((c) => c === 'list_activity').length;
    await page.getByTestId('activity-empty-action').click();
    await expect.poll(async () => (await calls(page)).filter((c) => c === 'list_activity').length).toBeGreaterThan(before);
  });

  test('a failed read says why and recovers with Try again', async ({ page }) => {
    await start(page);
    await fault(page, 'list_activity', { error: 'ledger is busy' });
    await openActivity(page);
    await expect(page.getByTestId('activity-error')).toContainText('ledger is busy');
    await expect(page.getByTestId('activity-empty')).toHaveCount(0);
    await heal(page, 'list_activity');
    await page.getByTestId('activity-retry').click();
    await expect(page.getByTestId('activity-error')).toHaveCount(0);
    await expect(page.getByTestId('activity-empty')).toBeVisible();
  });

  test('entries already read stay, marked as possibly out of date, when a later read fails', async ({ page }) => {
    await start(page);
    await record(page, 'First');
    await openActivity(page);
    await expect(page.getByTestId('activity-row')).toHaveCount(1);
    await fault(page, 'list_activity', { error: 'ledger is busy' });
    await record(page, 'Second');
    await expect(page.getByTestId('activity-error')).toContainText('may be out of date');
    await expect(page.getByTestId('activity-row')).toHaveCount(1);
  });

  test('the keyboard moves between entries, opens details and reaches the row buttons', async ({ page }) => {
    await start(page);
    await record(page, 'Older', true, 'older detail');
    await record(page, 'Newer', true, 'newer detail');
    await openActivity(page);
    const rows = page.getByTestId('activity-row');
    await expect(rows).toHaveCount(2);
    // One entry in the tab order.
    await expect(page.locator('[data-testid="activity-row"][tabindex="0"]')).toHaveCount(1);
    await rows.first().focus();
    await page.keyboard.press('ArrowDown');
    await expect(rows.nth(1)).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(rows.nth(1).getByTestId('activity-details')).toContainText('older detail');
    await page.keyboard.press('Enter');
    await expect(rows.nth(1).getByTestId('activity-details')).toHaveCount(0);
    await page.keyboard.press('Home');
    await expect(rows.first()).toBeFocused();
    await page.keyboard.press('Tab');
    await expect(rows.first().getByTestId('activity-row-toggle')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(rows.first().getByTestId('activity-details')).toContainText('newer detail');
  });

  test('the three views are tabs the arrow keys move between', async ({ page }) => {
    await start(page);
    await openActivity(page);
    await page.getByTestId('activity-view-activity').focus();
    await page.keyboard.press('ArrowRight');
    await expect(page.getByTestId('activity-view-orders')).toBeFocused();
    await expect(page.getByTestId('order-timeline')).toBeVisible();
    await page.keyboard.press('ArrowRight');
    await expect(page.getByTestId('ledger-integrity')).toBeVisible();
  });

  test('says when only the newest entries are read', async ({ page }) => {
    await start(page);
    await page.evaluate(() => {
      const w = window as unknown as { __apexMock: { recordActivity: (...a: unknown[]) => unknown } };
      for (let i = 0; i < 1001; i += 1) w.__apexMock.recordActivity('user', 'model.train', 'model', 'm', `Entry ${i}`);
    });
    await openActivity(page);
    await expect(page.getByTestId('activity-truncated')).toContainText('newest 1,000');
  });
});

test.describe('Order audit timeline', () => {
  async function openOrders(page: Page) {
    await openActivity(page);
    await page.getByTestId('activity-view-orders').click();
  }

  test('loading, then empty with a way to the order ticket', async ({ page }) => {
    await log(page);
    await start(page);
    await fault(page, 'list_order_events', { delayMs: 1200 });
    await openOrders(page);
    await expect(page.getByTestId('orders-loading')).toBeVisible();
    await expect(page.getByTestId('orders-empty')).toContainText('No orders recorded yet.');
    await page.getByTestId('orders-empty-action').click();
    await expect(page.getByTestId('order-entry-panel')).toBeVisible();
    expect(await calls(page)).not.toContain('place_order');
  });

  test('a failed read recovers with Try again', async ({ page }) => {
    await start(page);
    await fault(page, 'list_order_events', { error: 'The audit ledger is not open.' });
    await openOrders(page);
    await expect(page.getByTestId('orders-error')).toContainText('The audit ledger is not open.');
    await heal(page, 'list_order_events');
    await page.getByTestId('orders-retry').click();
    await expect(page.getByTestId('orders-error')).toHaveCount(0);
  });

  test('filtered to nothing offers to clear the filters, and arrows move between orders', async ({ page }) => {
    await start(page);
    await mock(page, 'placeOrderAs', null);
    await mock(page, 'placeOrderAs', null, { symbol: 'TCS.NS' });
    await openOrders(page);
    const groups = page.getByTestId('order-timeline-group');
    await expect(groups).toHaveCount(2);
    await groups.first().focus();
    await page.keyboard.press('ArrowDown');
    await expect(groups.nth(1)).toBeFocused();
    await page.getByTestId('orders-filter-id').fill('no such order');
    await expect(page.getByTestId('orders-no-match')).toBeVisible();
    await page.getByTestId('orders-no-match-clear').click();
    await expect(groups).toHaveCount(2);
  });

  test('an order whose outcome is unknown says so', async ({ page }) => {
    await start(page);
    await orderEvent(page, 'unknown-1', 'outcome_unknown', { reason: 'the request timed out', request_id: 'r1' });
    await openOrders(page);
    const group = page.getByTestId('order-timeline-group');
    await expect(group).toHaveAttribute('data-state', 'unknown');
    await expect(group.getByTestId('order-final-status')).toHaveText('outcome unknown');
    await expect(group.getByTestId('order-event-facts')).toContainText('the request timed out');
  });

  test('an unknown order that was found at the broker is one timeline', () => {
    const event = (seq: number, order_id: string, name: string, data: Record<string, unknown> = {}): OrderEventDto =>
      ({ seq, ts: '2026-12-06T10:00:00Z', order_id, broker_id: 'zerodha', event: name, actor: 'user', source: null, data, hash: 'h', prev_hash: 'p' });
    const groups = groupOrderEvents([
      event(1, '', 'submitted', { request_id: 'r1' }),
      event(2, 'unknown-1', 'outcome_unknown', { request_id: 'r1' }),
      event(3, 'broker-9', 'outcome_resolved', { unknown_order_id: 'unknown-1', broker_order_id: 'broker-9' }),
      event(4, 'broker-9', 'status', { status: 'open' }),
    ]);
    expect(groups).toHaveLength(1);
    expect(groups[0].orderId).toBe('broker-9');
    expect(groups[0].state).toBe('open');
    expect(groups[0].events.map((e) => e.seq)).toEqual([1, 2, 3, 4]);
  });

  test('from the blotter: focus is held, history opens inside it, Escape steps back', async ({ page }) => {
    await start(page);
    await mock(page, 'createAutomationAsCopilot', 'Watcher');
    const id = await mock<string>(page, 'placeOrderAs', 'automation:auto_1');
    await page.getByTestId('tab-blotter').click();
    await page.getByTestId(`blotter-audit-${id}`).click();
    const drawer = page.getByTestId('order-audit-drawer');
    await expect(drawer).toBeVisible();
    await expect(page.getByTestId('order-audit-close')).toBeFocused();
    await drawer.getByTestId('order-source-link').click();
    await expect(page.getByTestId('audit-history-content')).toContainText('"name": "Watcher"');
    // The history is usable on top of the drawer.
    await page.getByTestId('audit-history-refresh').click();
    await expect(page.getByTestId('audit-history')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('audit-history')).toHaveCount(0);
    await expect(drawer).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(drawer).toHaveCount(0);
    await expect(page.getByTestId(`blotter-audit-${id}`)).toBeFocused();
  });
});

test.describe('Integrity check', () => {
  async function openIntegrity(page: Page) {
    await openActivity(page);
    await page.getByTestId('activity-view-integrity').click();
    await expect(page.getByTestId('ledger-integrity')).toBeVisible();
  }

  test('a skeleton while the status is read, then what has and has not been checked', async ({ page }) => {
    await start(page);
    await fault(page, 'ledger_status', { delayMs: 1200 });
    await openIntegrity(page);
    await expect(page.getByTestId('ledger-status-loading')).toBeVisible();
    await expect(page.getByTestId('ledger-state')).toContainText('Not verified since APEX started');
    await expect(page.getByTestId('ledger-counts')).toBeVisible();
  });

  test('a status that cannot be read is not reported as fine', async ({ page }) => {
    await start(page);
    await fault(page, 'ledger_status', { error: 'The audit ledger is not open.' });
    await openIntegrity(page);
    await expect(page.getByTestId('ledger-status-error')).toContainText('The audit ledger is not open.');
    await expect(page.getByTestId('ledger-state')).toHaveCount(0);
    await expect(page.getByTestId('ledger-badge-text')).toHaveText('Integrity not known');
    await heal(page, 'ledger_status');
    await page.getByTestId('ledger-status-retry').click();
    await expect(page.getByTestId('ledger-status-error')).toHaveCount(0);
    await expect(page.getByTestId('ledger-state')).toBeVisible();
  });

  test('a check that fails to run says why and can be run again', async ({ page }) => {
    await start(page);
    await openIntegrity(page);
    await fault(page, 'ledger_verify', { error: 'could not read the log', times: 1 });
    await page.getByTestId('ledger-verify').click();
    await expect(page.getByTestId('ledger-verify-error')).toContainText('could not read the log');
    await expect(page.getByTestId('ledger-verify-result')).toHaveCount(0);
    await page.getByTestId('ledger-verify').click();
    await expect(page.getByTestId('ledger-verify-summary')).toContainText('Everything checks out');
    await expect(page.getByTestId('ledger-verify-error')).toHaveCount(0);
  });

  test('has one Verify button on its own view', async ({ page }) => {
    await start(page);
    await openActivity(page);
    await expect(page.getByTestId('ledger-badge-verify')).toBeVisible();
    await page.getByTestId('activity-view-integrity').click();
    await expect(page.getByTestId('ledger-badge-verify')).toHaveCount(0);
    await expect(page.getByTestId('ledger-verify')).toBeVisible();
  });
});

test.describe('Risk and trading halt', () => {
  test('shows only what has been read: a skeleton, then the reported limits', async ({ page }) => {
    await start(page);
    await fault(page, 'get_risk_status', { delayMs: 1500 });
    await fault(page, 'get_live_status', { delayMs: 1500 });
    await openHealth(page);
    await expect(page.getByTestId('risk-loading')).toBeVisible();
    await expect(page.getByTestId('health-risk-max-loss')).toHaveCount(0);
    await expect(page.getByTestId('health-risk-max-loss')).toContainText('50,000.00', { timeout: 10000 });
    await expect(page.getByTestId('health-risk-state')).toContainText('Trading allowed');
    await expect(page.getByTestId('health-live-state')).toContainText('Off');
    await expect(page.getByTestId('health-live-orders')).toContainText('0 of 50');
    await expect(page.getByTestId('health-live-qty')).toContainText('1000');
    await expect(page.getByTestId('health-risk-max-order')).toContainText('saved setting');
  });

  test('risk that cannot be read is an error with a retry, never "allowed"', async ({ page }) => {
    await start(page);
    await fault(page, 'get_risk_status', { error: 'engine not ready' });
    await openHealth(page);
    await expect(page.getByTestId('risk-error')).toContainText('engine not ready');
    await expect(page.getByTestId('health-risk-state')).toHaveCount(0);
    await expect(page.getByTestId('health-reset-halt')).toHaveCount(0);
    await heal(page, 'get_risk_status');
    await page.getByTestId('risk-retry').click();
    await expect(page.getByTestId('health-risk-state')).toContainText('Trading allowed');
  });

  test('resetting a halt asks first, with focus on Cancel', async ({ page }) => {
    await log(page);
    await start(page);
    await openHealth(page);
    await expect(page.getByTestId('health-reset-halt')).toBeDisabled();
    await api(page, 'killSwitch');
    const reset = page.getByTestId('health-reset-halt');
    await expect(reset).toBeEnabled({ timeout: 10000 });
    await expect(page.getByTestId('health-risk-state')).toContainText('Trading halted');
    await expect(page.getByTestId('health-risk-reason')).toContainText('kill switch');
    await reset.focus();
    await page.keyboard.press('Enter');
    const dialog = page.getByRole('alertdialog');
    await expect(dialog).toContainText('back to zero');
    await expect(dialog).toContainText('Automations paused by the kill switch');
    await expect(dialog).toContainText('Live trading stays off');
    await expect(page.getByTestId('confirm-cancel')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(dialog).toHaveCount(0);
    await expect(reset).toBeFocused();
    expect(await calls(page)).not.toContain('reset_halt');
    await reset.click();
    await page.getByTestId('confirm-accept').click();
    await expect(page.getByTestId('health-risk-state')).toContainText('Trading allowed');
    expect((await calls(page)).filter((c) => c === 'reset_halt')).toHaveLength(1);
    expect(await calls(page)).not.toContain('set_live_armed');
  });

  test('a reset that fails stays asked, with the reason', async ({ page }) => {
    await start(page);
    await api(page, 'killSwitch');
    await openHealth(page);
    await fault(page, 'reset_halt', { error: 'could not write the halt file', times: 1 });
    await page.getByTestId('health-reset-halt').click();
    await page.getByTestId('confirm-accept').click();
    await expect(page.getByRole('alertdialog')).toContainText('could not write the halt file');
    await page.getByTestId('confirm-accept').click();
    await expect(page.getByRole('alertdialog')).toHaveCount(0);
    await expect(page.getByTestId('health-risk-state')).toContainText('Trading allowed');
  });

  test('says that live orders resume at once when live trading is armed', async ({ page }) => {
    await start(page);
    await api(page, 'killSwitch');
    await api(page, 'setLiveArmed', true);
    await openHealth(page);
    await expect(page.getByTestId('health-live-state')).toContainText('Armed', { timeout: 10000 });
    await page.getByTestId('health-reset-halt').click();
    await expect(page.getByRole('alertdialog')).toContainText('Live trading is armed');
  });

  test('the limits are changed in settings', async ({ page }) => {
    await start(page);
    await openHealth(page);
    await page.getByTestId('health-limits-change').click();
    await expect(page.getByTestId('settings-pane-trading')).toBeVisible();
  });
});

test.describe('System and adapter health', () => {
  const patch = (page: Page, value: Partial<SystemHealthDto>) =>
    page.addInitScript((v) => { (window as unknown as { __mockHealthPatch: unknown }).__mockHealthPatch = v; }, value);

  test('a skeleton until the first read, and no made-up figures', async ({ page }) => {
    await start(page);
    await fault(page, 'get_system_health', { delayMs: 1500 });
    await openHealth(page);
    await expect(page.getByTestId('health-loading')).toBeVisible();
    await expect(page.getByTestId('health-uptime')).toHaveCount(0);
    await expect(page.getByTestId('health-uptime')).toContainText(/\d+h \d+m \d+s/, { timeout: 10000 });
  });

  test('a failed read recovers with Try again', async ({ page }) => {
    await start(page);
    await fault(page, 'get_system_health', { error: 'backend busy' });
    await openHealth(page);
    await expect(page.getByTestId('health-error')).toContainText('backend busy');
    await heal(page, 'get_system_health');
    await page.getByTestId('health-retry').click();
    await expect(page.getByTestId('health-error')).toHaveCount(0);
    await expect(page.getByTestId('health-uptime')).toBeVisible();
  });

  test('figures stay, marked as possibly out of date, when a later read fails', async ({ page }) => {
    await start(page);
    await openHealth(page);
    await expect(page.getByTestId('health-memory')).toContainText('128 MB');
    await fault(page, 'get_system_health', { error: 'backend busy' });
    await expect(page.getByTestId('health-error')).toContainText('may be out of date', { timeout: 10000 });
    await expect(page.getByTestId('health-memory')).toContainText('128 MB');
  });

  test('memory the app does not measure is "Not reported", not 0 MB', async ({ page }) => {
    await patch(page, { memory_usage_mb: 0 });
    await start(page);
    await openHealth(page);
    await expect(page.getByTestId('health-memory')).toContainText('Not reported');
    await expect(page.getByTestId('health-memory')).not.toContainText('0 MB');
  });

  test('running strategies are counted from the sessions, since health does not count them', async ({ page }) => {
    await start(page);
    await mock(page, 'setMockSessions', [session({ path: 'strategies/a.py' }), session({ path: 'strategies/b.py', state: 'stopped' })]);
    await openHealth(page);
    await expect(page.getByTestId('health-active-strategies')).toContainText('1');
    await fault(page, 'list_strategy_session_details', { error: 'no' });
    await expect(page.getByTestId('health-active-strategies')).toContainText('Not known', { timeout: 10000 });
  });

  test('a degraded adapter says so in words with its message', async ({ page }) => {
    await patch(page, { adapters: [
      { adapter_id: 'zerodha', adapter_type: 'execution', status: 'degraded', message: 'Awaiting session token', last_check: new Date().toISOString() },
      { adapter_id: 'angel_one', adapter_type: 'execution', status: 'unhealthy', message: 'Refused', last_check: new Date().toISOString() },
    ] });
    await start(page);
    await openHealth(page);
    const adapter = page.getByTestId('adapter-zerodha');
    await expect(adapter).toContainText('degraded');
    await expect(adapter).toContainText('Awaiting session token');
    await expect(adapter).toContainText('Execution');
    await expect(page.getByTestId('adapter-angel_one')).toContainText('unhealthy');
  });

  test('no adapter reporting is said, with a way to the accounts', async ({ page }) => {
    await patch(page, { adapters: [] });
    await start(page);
    await openHealth(page);
    await expect(page.getByTestId('health-no-adapters')).toContainText('No adapter reports its health.');
    await page.getByTestId('health-adapters-action').click();
    await expect(page.getByTestId('settings-pane-accounts')).toBeVisible();
  });
});
