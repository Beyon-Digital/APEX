import { expect, test, type Page } from '@playwright/test';
import { automationState, runPosition, sessionState, type RunContext } from '../src/lib/runs';
import type { BrokerAccess } from '../src/lib/brokerAccess';
import { automation, automationRow, openRun, session, sessionRow } from './runHelpers';
import { arm, calls, connectZerodha, fault, faultAtStart, held, logCommands, mock, open, position, violations } from './tradeHelpers';

const paper = { id: 'paper', name: 'Paper Trading', live: false, blocked: null, adapter: {}, connection: null } as unknown as BrokerAccess;
const zerodha = { id: 'zerodha', name: 'Zerodha Kite', live: true, blocked: null, adapter: {}, connection: { authenticated: true } } as unknown as BrokerAccess;
const now = Date.parse('2026-12-05T10:00:00Z');
const ctx: RunContext = { armed: true, halted: false, now };
const at = (secondsAgo: number) => new Date(now - secondsAgo * 1000).toISOString();

test.describe('What a run is doing, in words', () => {
  test('a session', () => {
    const run = session({ path: 'strategies/a.py' });
    expect(sessionState(run, paper, ctx, false).label).toBe('Running');
    expect(sessionState(run, paper, ctx, true).label).toBe('Stopping');
    expect(sessionState({ ...run, state: 'starting' }, paper, ctx, false).label).toBe('Starting');
    expect(sessionState(run, paper, { ...ctx, armed: false }, false).label).toBe('Running');
    expect(sessionState(run, zerodha, { ...ctx, armed: false }, false).label).toBe('Running, live disarmed');
    expect(sessionState(run, zerodha, { ...ctx, halted: true }, false).label).toBe('Running, trading halted');
    expect(sessionState({ ...run, state: 'stopped' }, paper, ctx, false).label).toBe('Stopped');
    expect(sessionState({ ...run, state: 'stopped', held: true }, paper, ctx, false).label).toBe('Stopped, position left open');
    expect(sessionState({ ...run, state: 'error', last_error: 'boom' }, paper, ctx, false)).toMatchObject({ label: 'Failed', tone: 'bad' });
    expect(sessionState({ ...run, state: 'error', held: true }, paper, ctx, false).label).toBe('Failed, position left open');
  });

  test('an automation, the first reason that applies winning', () => {
    const rule = automation({ id: '1', last_run_at: at(10), created_at: at(10_000) });
    expect(automationState(rule, paper, ctx).label).toBe('On');
    expect(automationState({ ...rule, enabled: false }, zerodha, { ...ctx, halted: true }).label).toBe('Off');
    expect(automationState(rule, { ...zerodha, blocked: 'No live orders.' }, { ...ctx, halted: true }).label).toBe('On, orders blocked');
    expect(automationState(rule, { ...zerodha, connection: { authenticated: false } } as unknown as BrokerAccess, ctx).label).toBe('On, broker not connected');
    expect(automationState(rule, paper, { ...ctx, halted: true }).label).toBe('On, trading halted');
    expect(automationState(rule, zerodha, { ...ctx, armed: false }).label).toBe('On, live disarmed');
    expect(automationState(rule, paper, { ...ctx, armed: false }).label).toBe('On');
    expect(automationState({ ...rule, last_result: 'blocked: daily order cap reached (5)' }, paper, ctx).label).toBe('On, last run blocked');
    expect(automationState({ ...rule, last_result: 'order rejected: halted' }, paper, ctx).label).toBe('On, last order rejected');
    expect(automationState({ ...rule, last_result: 'signal error: no data' }, paper, ctx).label).toBe('On, signal error');
  });

  test('a rule that has not run for three intervals is overdue, counting from when it was switched on', () => {
    const rule = automation({ id: '1', interval_secs: 60, last_run_at: at(200), created_at: at(10_000) });
    expect(automationState(rule, paper, ctx).label).toBe('On, overdue');
    expect(automationState({ ...rule, last_run_at: at(100) }, paper, ctx).label).toBe('On');
    expect(automationState({ ...rule, last_run_at: null, created_at: at(30) }, paper, ctx).label).toBe('On');
    expect(automationState({ ...rule, last_run_at: null }, paper, ctx).label).toBe('On, overdue');
    expect(automationState(rule, paper, { ...ctx, switchedOnAt: { '1': now - 5_000 } }).label).toBe('On');
  });

  test('a position is the account\'s in that symbol at that broker, added up across products', () => {
    const rows = [position({ symbol: 'INFY.NS', quantity: 10, pnl: 50, product: 'CNC' }), position({ symbol: 'INFY.NS', quantity: 4, side: 'Sell', pnl: -20, product: 'MIS' })];
    expect(runPosition('paper', 'infy.ns', rows, 'paper', true)).toEqual({ state: 'long', quantity: 6, pnl: 30 });
    expect(runPosition('paper', 'TCS.NS', rows, 'paper', true)).toEqual({ state: 'flat', quantity: 0, pnl: null });
    expect(runPosition('zerodha', 'INFY.NS', rows, 'paper', true)).toEqual({ state: 'unknown', quantity: 0, pnl: null });
    expect(runPosition('paper', 'INFY.NS', rows, 'paper', false)).toEqual({ state: 'unknown', quantity: 0, pnl: null });
  });
});

async function seed(page: Page, sessions: unknown[], automations: unknown[], positions?: unknown[]) {
  await mock(page, 'setMockSessions', sessions);
  await mock(page, 'setMockAutomations', automations);
  if (positions) await mock(page, 'setMockPositions', positions);
}

async function start(page: Page, sessions: unknown[] = [], automations: unknown[] = [], positions?: unknown[]) {
  await logCommands(page);
  await open(page);
  await seed(page, sessions, automations, positions);
  await openRun(page);
}

test.describe('The Run grid', () => {
  test('every session and automation is in one grid: what, mode, broker, position, P&L, last action and state', async ({ page }) => {
    await connectZerodhaFirst(page);
    await seed(page,
      [session({ path: 'strategies/momentum.py' })],
      [automation({ id: 'a1', name: 'Nightly INFY', broker_id: 'zerodha', symbol: 'NHPC.NS', last_result: 'placed BUY 5 NHPC.NS @ mkt (order 7)' })],
      [position({ symbol: 'RELIANCE.NS', quantity: 3, pnl: 120.5 }), held({ pnl: -42 })]);
    await openRun(page);

    const strategy = sessionRow(page, 'momentum.py');
    await expect(strategy).toContainText('momentum.py');
    await expect(strategy).toContainText('Strategy');
    await expect(strategy).toContainText('RELIANCE.NS');
    await expect(strategy.getByTestId('run-mode')).toHaveText('Paper');
    await expect(strategy.getByTestId('run-broker')).toHaveText('Paper Trading');
    await expect(strategy.getByTestId('run-position')).toHaveText('Long 3', { timeout: 8000 });
    await expect(strategy.getByTestId('run-pnl')).toHaveText('+120.50 INR');
    await expect(strategy.getByTestId('run-state')).toHaveText('Running');
    await expect(page.getByTestId('run-last-action').filter({ hasText: 'Quote-sampled 1m bar close 150.2' })).toBeVisible();

    const rule = automationRow(page, 'a1');
    await expect(rule).toContainText('Nightly INFY');
    await expect(rule).toContainText('Automation');
    await expect(rule.getByTestId('run-mode')).toHaveText('Live');
    await expect(rule.getByTestId('run-mode')).toHaveAttribute('data-mode', 'live');
    await expect(rule.getByTestId('run-broker')).toHaveText('Zerodha Kite');
    await expect(rule.getByTestId('run-state')).toHaveText('On, live disarmed', { timeout: 8000 });
    await expect(page.getByTestId('run-last-action').filter({ hasText: 'placed BUY 5 NHPC.NS' })).toContainText(/\d{2}:\d{2}:\d{2} /);
    await expect(page.getByTestId('run-summary')).toHaveText('2 active, 1 live');
    await expect(page.getByTestId('run-footnote')).toContainText('not what one run made');
  });

  test('runs that trade the same symbol at the same broker say their position is shared', async ({ page }) => {
    await start(page, [session({ path: 'strategies/a.py', symbol: 'INFY.NS' })], [automation({ id: 'a1' }), automation({ id: 'a2', symbol: 'TCS.NS' })],
      [position({ symbol: 'INFY.NS', quantity: 2 })]);
    await expect(sessionRow(page, 'a.py').getByTestId('run-position')).toHaveText('Long 2, shared', { timeout: 8000 });
    await expect(automationRow(page, 'a1').getByTestId('run-position')).toHaveText('Long 2, shared');
    await expect(automationRow(page, 'a2').getByTestId('run-position')).toHaveText('Flat');
  });

  test('skeletons while loading, then the empty grid offers the next step', async ({ page }) => {
    await faultAtStart(page, 'list_automations', { delayMs: 1500 });
    await open(page);
    await openRun(page);
    await expect(page.getByTestId('grid-loading')).toBeVisible();
    await expect(page.getByTestId('run-panel')).toContainText('No strategy session or automation yet.');
    await page.getByTestId('run-panel').getByRole('button', { name: 'Create an automation' }).click();
    await expect(page.getByTestId('automations-panel')).toBeVisible();
  });

  test('one list that cannot be read keeps the other, says so, and recovers', async ({ page }) => {
    await start(page, [session({ path: 'strategies/a.py' })], [automation({ id: 'a1' })]);
    await expect(page.getByTestId('run-row')).toHaveCount(2);
    await fault(page, 'list_automations', { error: 'the engine is busy' });
    const panel = page.getByTestId('run-panel');
    await expect(panel.getByRole('alert')).toContainText('the engine is busy', { timeout: 8000 });
    await expect(panel.getByRole('alert')).toContainText('out of date');
    await expect(page.getByTestId('run-row')).toHaveCount(2);
    await fault(page, 'list_automations', null);
    await panel.getByRole('button', { name: 'Try again' }).click();
    await expect(panel.getByRole('alert')).toHaveCount(0);
  });

  test('when nothing can be read it says why and offers to try again', async ({ page }) => {
    await faultAtStart(page, 'list_automations', { error: 'not ready' });
    await faultAtStart(page, 'list_strategy_session_details', { error: 'not ready' });
    await open(page);
    await openRun(page);
    await expect(page.getByTestId('run-panel').getByRole('alert')).toContainText('not ready');
    await fault(page, 'list_automations', null);
    await fault(page, 'list_strategy_session_details', null);
    await page.getByTestId('run-panel').getByRole('button', { name: 'Try again' }).click();
    await expect(page.getByTestId('run-panel')).toContainText('No strategy session or automation yet.');
  });

  test('filters by mode and by what is active', async ({ page }) => {
    await start(page,
      [session({ path: 'strategies/a.py' }), session({ path: 'strategies/old.py', state: 'stopped', symbol: 'TCS.NS' })],
      [automation({ id: 'a1', broker_id: 'zerodha' }), automation({ id: 'a2', enabled: false })]);
    await expect(page.getByTestId('run-row')).toHaveCount(4);
    await page.getByTestId('run-filter-show').selectOption('active');
    await expect(page.getByTestId('run-row')).toHaveCount(2);
    await page.getByTestId('run-filter-mode').selectOption('live');
    await expect(page.getByTestId('run-row')).toHaveCount(1);
    await expect(automationRow(page, 'a1')).toBeVisible();
    await page.getByTestId('run-filter-mode').selectOption('paper');
    await page.getByTestId('run-filter-show').selectOption('all');
    await expect(page.getByTestId('run-row')).toHaveCount(3);
  });

  test('filtering everything away offers to clear the filters', async ({ page }) => {
    await start(page, [], [automation({ id: 'a1' })]);
    await page.getByTestId('run-filter-mode').selectOption('live');
    await page.getByTestId('run-panel').getByRole('button', { name: 'Clear filters' }).click();
    await expect(page.getByTestId('run-row')).toHaveCount(1);
  });

  test('Open goes to the strategy editor or to the rule', async ({ page }) => {
    await start(page, [session({ path: 'strategies/a.py', state: 'stopped' })], [automation({ id: 'a1' })]);
    await automationRow(page, 'a1').getByTestId('run-open').click();
    await expect(page.locator('[data-testid="automation-row"][data-rule-id="a1"]')).toBeVisible();
    await openRun(page);
    await sessionRow(page, 'a.py').getByTestId('run-open').click();
    await expect(page.getByTestId('tab-strategy')).toHaveAttribute('aria-current', 'page');
  });
});

async function connectZerodhaFirst(page: Page) {
  await logCommands(page);
  await open(page);
  await connectZerodha(page);
}

test.describe('Stopping a session', () => {
  test('a paper session holding nothing stops at once', async ({ page }) => {
    await start(page, [session({ path: 'strategies/a.py' })]);
    await sessionRow(page, 'a.py').getByTestId('run-stop').click();
    await expect(page.getByRole('alertdialog')).toHaveCount(0);
    await expect(sessionRow(page, 'a.py').getByTestId('run-state')).toHaveText('Stopped');
    await expect(sessionRow(page, 'a.py').getByTestId('run-stop')).toHaveCount(0);
    expect(await calls(page, 'stop_strategy_file')).toEqual([{ path: 'strategies/a.py' }]);
  });

  test('one holding a position asks first and says an order will be sent; Cancel has the focus', async ({ page }) => {
    await start(page, [session({ path: 'strategies/a.py', held: true, quantity: 4 })]);
    await sessionRow(page, 'a.py').getByTestId('run-stop').click();
    const dialog = page.getByTestId('run-stop-dialog');
    await expect(dialog).toContainText('market order to close what it opened, up to 4 RELIANCE.NS');
    await expect(dialog).toHaveAttribute('data-mode', 'paper');
    await expect(page.getByTestId('confirm-cancel')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(dialog).toHaveCount(0);
    expect(await calls(page, 'stop_strategy_file')).toEqual([]);
    await sessionRow(page, 'a.py').getByTestId('run-stop').click();
    await page.getByTestId('confirm-accept').click();
    await expect(sessionRow(page, 'a.py').getByTestId('run-state')).toHaveText('Stopped');
  });

  test('a live session always asks, and warns when a disarmed account will keep the position', async ({ page }) => {
    await connectZerodhaFirst(page);
    await seed(page, [session({ path: 'strategies/live.py', broker_id: 'zerodha', symbol: 'NHPC.NS', held: true })], []);
    await openRun(page);
    await sessionRow(page, 'live.py').getByTestId('run-stop').click();
    const dialog = page.getByTestId('run-stop-dialog');
    await expect(dialog).toHaveAttribute('data-mode', 'live');
    await expect(dialog).toContainText('Zerodha Kite');
    await expect(dialog).toContainText('Live trading is disarmed, so that order will be refused and the position will stay open');
    await expect(page.getByTestId('confirm-accept')).toHaveText('Stop live session');
    await page.getByTestId('confirm-accept').click();
    await expect(sessionRow(page, 'live.py').getByTestId('run-state')).toHaveText('Stopped, position left open');
  });

  test('a stop that fails is reported with a way to try again', async ({ page }) => {
    await start(page, [session({ path: 'strategies/a.py' })]);
    await fault(page, 'stop_strategy_file', { error: 'lock poisoned', times: 1 });
    await sessionRow(page, 'a.py').getByTestId('run-stop').click();
    const failed = page.getByTestId('run-action-error');
    await expect(failed).toContainText('Could not stop a.py: lock poisoned');
    await expect(sessionRow(page, 'a.py').getByTestId('run-state')).toHaveText('Running');
    await failed.getByRole('button', { name: 'Try again' }).click();
    await expect(sessionRow(page, 'a.py').getByTestId('run-state')).toHaveText('Stopped');
    await expect(failed).toHaveCount(0);
  });
});

test.describe('Switching automations on and off', () => {
  const sent = (page: Page) => calls(page, 'set_automation_enabled');

  test('off is one press, and says when a position stays open', async ({ page }) => {
    await start(page, [], [automation({ id: 'a1', name: 'Nightly' })], [position({ symbol: 'INFY.NS', quantity: 2 })]);
    await expect(automationRow(page, 'a1').getByTestId('run-position')).toHaveText('Long 2', { timeout: 8000 });
    await automationRow(page, 'a1').getByTestId('run-switch-off').click();
    await expect(page.getByRole('alertdialog')).toHaveCount(0);
    await expect(automationRow(page, 'a1').getByTestId('run-state')).toHaveText('Off');
    await expect(page.getByTestId('run-notice')).toContainText('Nightly is off. The long position of 2 INFY.NS stays open.');
    expect(await sent(page)).toEqual([{ id: 'a1', enabled: false }]);
  });

  test('from the keyboard, focus stays with the run after switching it or stopping it', async ({ page }) => {
    await start(page, [session({ path: 'strategies/z.py' })], [automation({ id: 'a1', name: 'Alpha' }), automation({ id: 'a2', name: 'Beta' })]);
    await automationRow(page, 'a1').getByTestId('run-switch-off').focus();
    await page.keyboard.press('Enter');
    await expect(automationRow(page, 'a1').getByTestId('run-state')).toHaveText('Off');
    await expect(automationRow(page, 'a1').getByTestId('run-switch-on')).toBeFocused();
    await expect(page.getByTestId('run-row').first()).toHaveAttribute('data-run', 'automation:a1');
    await sessionRow(page, 'z.py').getByTestId('run-stop').focus();
    await page.keyboard.press('Enter');
    await expect(sessionRow(page, 'z.py').getByTestId('run-state')).toHaveText('Stopped');
    await expect(sessionRow(page, 'z.py')).toBeFocused();
  });

  test('on is one press for paper', async ({ page }) => {
    await start(page, [], [automation({ id: 'a1', enabled: false, last_run_at: new Date(Date.now() - 86_400_000).toISOString() })]);
    await automationRow(page, 'a1').getByTestId('run-switch-on').click();
    await expect(page.getByRole('alertdialog')).toHaveCount(0);
    await expect(automationRow(page, 'a1').getByTestId('run-state')).toHaveText('On');
    expect(await sent(page)).toEqual([{ id: 'a1', enabled: true }]);
  });

  test('on for a live rule asks first, with Cancel focused so a second Enter never enables', async ({ page }) => {
    await connectZerodhaFirst(page);
    await seed(page, [], [automation({ id: 'a1', name: 'Live NHPC', broker_id: 'zerodha', symbol: 'NHPC.NS', quantity: 3, enabled: false })]);
    await openRun(page);
    const button = automationRow(page, 'a1').getByTestId('run-switch-on');
    await button.focus();
    await page.keyboard.press('Enter');
    const dialog = page.getByTestId('run-enable-dialog');
    await expect(dialog).toHaveAttribute('data-mode', 'live');
    await expect(dialog).toContainText('market orders of up to 3 NHPC.NS to Zerodha Kite without asking again');
    await expect(dialog).toContainText('Live trading is disarmed: its orders are refused until you arm it.');
    await expect(page.getByTestId('confirm-cancel')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(dialog).toHaveCount(0);
    expect(await sent(page)).toEqual([]);

    await arm(page);
    await button.click();
    await expect(dialog).toContainText('Live trading is armed: its next order can reach the market.');
    await page.getByTestId('confirm-accept').click();
    await expect(automationRow(page, 'a1').getByTestId('run-state')).toHaveText('On', { timeout: 8000 });
    expect(await sent(page)).toEqual([{ id: 'a1', enabled: true, confirmationId: expect.any(String) }]);
  });

  test('the question is void when the rule changes while it is open', async ({ page }) => {
    const rule = automation({ id: 'a1', broker_id: 'zerodha', enabled: false, quantity: 1 });
    await start(page, [], [rule]);
    await automationRow(page, 'a1').getByTestId('run-switch-on').click();
    await expect(page.getByTestId('confirm-accept')).toBeEnabled();
    await mock(page, 'setMockAutomations', [{ ...rule, quantity: 50 }]);
    await expect(page.getByTestId('run-enable-dialog')).toContainText('This rule changed', { timeout: 8000 });
    await expect(page.getByTestId('confirm-accept')).toBeDisabled();
  });

  test('a broker that may not take live orders cannot be switched on, and says why; off still works', async ({ page }) => {
    await start(page, [], [
      automation({ id: 'a1', broker_id: 'angel_one', enabled: false }),
      automation({ id: 'a2', broker_id: 'angel_one', enabled: true }),
    ]);
    const on = automationRow(page, 'a1').getByTestId('run-switch-on');
    await expect(on).toBeDisabled();
    await expect(on).toHaveAttribute('title', /instruments are not mapped/);
    await expect(automationRow(page, 'a2').getByTestId('run-state')).toHaveText('On, orders blocked');
    await automationRow(page, 'a2').getByTestId('run-switch-off').click();
    await expect(automationRow(page, 'a2').getByTestId('run-state')).toHaveText('Off');
  });

  test('without the adapter list a live rule cannot be switched on', async ({ page }) => {
    await faultAtStart(page, 'list_adapter_capabilities', { error: 'unavailable' });
    await start(page, [], [automation({ id: 'a1', broker_id: 'zerodha', enabled: false })]);
    await expect(automationRow(page, 'a1').getByTestId('run-switch-on')).toBeDisabled();
  });

  test('the Resume button in Automations asks the same question for a live rule', async ({ page }) => {
    await start(page, [], [automation({ id: 'a1', broker_id: 'zerodha', enabled: false })]);
    await page.getByTestId('tab-automations').click();
    await page.getByTestId('automation-toggle').click();
    await expect(page.getByTestId('run-enable-dialog')).toBeVisible();
    await page.getByTestId('confirm-cancel').click();
    expect(await sent(page)).toEqual([]);
    await page.getByTestId('automation-toggle').click();
    await page.getByTestId('confirm-accept').click();
    await expect(page.getByTestId('automation-toggle')).toHaveText('Pause');
  });

  test('a switch that fails is reported with a way to try again', async ({ page }) => {
    await start(page, [], [automation({ id: 'a1', name: 'Nightly' })]);
    await fault(page, 'set_automation_enabled', { error: 'disk full', times: 1 });
    await automationRow(page, 'a1').getByTestId('run-switch-off').click();
    await expect(page.getByTestId('run-action-error')).toContainText('Could not switch off Nightly: disk full');
    await page.getByTestId('run-action-error').getByRole('button', { name: 'Try again' }).click();
    await expect(automationRow(page, 'a1').getByTestId('run-state')).toHaveText('Off');
  });
});

test.describe('Logs', () => {
  test('Enter on a row opens its logs and never stops it; Escape closes and returns to the row', async ({ page }) => {
    await start(page, [session({ path: 'strategies/a.py', recent_logs: ['first line', 'second line'] })]);
    const row = sessionRow(page, 'a.py');
    await row.focus();
    await page.keyboard.press('Enter');
    const sheet = page.getByTestId('run-detail');
    await expect(sheet).toContainText('a.py');
    await expect(sheet.getByTestId('run-log-line')).toHaveText(['first line', 'second line']);
    await expect(sheet).toContainText('12 bars');
    await page.keyboard.press('Escape');
    await expect(sheet).toHaveCount(0);
    await expect(row).toBeFocused();
    expect(await calls(page, 'stop_strategy_file')).toEqual([]);
  });

  test('an automation shows its last result and what was recorded about it', async ({ page }) => {
    await start(page, [], [automation({ id: 'a1', name: 'Nightly' })]);
    await automationRow(page, 'a1').getByTestId('run-switch-off').click();
    await automationRow(page, 'a1').getByTestId('run-logs').click();
    const sheet = page.getByTestId('run-detail');
    await expect(sheet).toContainText('no-op: signal=0');
    await expect(sheet.getByTestId('run-activity-item').first()).toContainText('automation Nightly');
    expect((await calls(page, 'list_activity')).at(-1)).toMatchObject({ kind: 'automation', targetId: 'a1' });
  });

  test('a log that cannot be read says so and recovers', async ({ page }) => {
    await start(page, [], [automation({ id: 'a1' })]);
    await fault(page, 'list_activity', { error: 'ledger busy' });
    await automationRow(page, 'a1').getByTestId('run-logs').click();
    const sheet = page.getByTestId('run-detail');
    await expect(sheet.getByRole('alert')).toContainText('ledger busy');
    await fault(page, 'list_activity', null);
    await sheet.getByRole('button', { name: 'Try again' }).click();
    await expect(sheet.getByRole('alert')).toHaveCount(0);
    await expect(sheet).toContainText('Nothing has been recorded');
  });
});

test.describe('Getting to Run', () => {
  test('the running count in the status strip goes there', async ({ page }) => {
    await start(page, [], [automation({ id: 'a1' })]);
    await page.getByTestId('tab-chart').click();
    await page.getByTestId('running-count').click();
    await expect(page.getByTestId('tab-running')).toHaveAttribute('aria-current', 'page');
  });

  test('the command bar knows it', async ({ page }) => {
    await open(page);
    await page.getByTestId('command-bar-input').fill(':running');
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('run-panel')).toBeVisible();
  });
});

for (const scheme of ['light', 'dark'] as const) {
  test(`the Run area passes the accessibility checks, ${scheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    await start(page,
      [session({ path: 'strategies/a.py', held: true }), session({ path: 'strategies/b.py', state: 'error', last_error: 'No fresh market data' })],
      [automation({ id: 'a1', broker_id: 'zerodha', enabled: false }), automation({ id: 'a2' })]);
    const found: string[] = [...await violations(page)];
    await automationRow(page, 'a1').getByTestId('run-switch-on').click();
    found.push(...await violations(page));
    await page.keyboard.press('Escape');
    await sessionRow(page, 'a.py').getByTestId('run-logs').click();
    found.push(...await violations(page));
    expect(found).toEqual([]);
  });
}
