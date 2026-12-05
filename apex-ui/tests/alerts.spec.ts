import { expect, test, type Page } from '@playwright/test';
import { calls, fault, faultAtStart, logCommands, mock, open, violations } from './tradeHelpers';

const create = (page: Page) => page.getByTestId('create-alert-button').click();
const dialog = (page: Page) => page.getByTestId('alert-form');
const save = (page: Page) => page.getByTestId('alert-save-button').click();
const sent = async (page: Page) => (await calls<{ ruleJson: string }>(page, 'add_alert')).map((args) => JSON.parse(args.ruleJson));
const fire = (page: Page, ruleId: string, message: string, severity = 'Warning') => mock(page, 'fireAlert', ruleId, message, severity);
const history = (page: Page) => page.getByTestId('alerts-tab-history').click();

test.describe('The create form', () => {
  test.beforeEach(async ({ page }) => { await logCommands(page); await open(page); await create(page); });

  test('says what will happen, and that alerts never place orders', async ({ page }) => {
    await expect(dialog(page)).toContainText('They never place orders.');
    await page.getByTestId('alert-symbol-input').fill('aapl');
    await page.getByTestId('alert-symbol-input').press('Tab');
    await page.getByTestId('alert-value-input').fill('140');
    await expect(page.getByTestId('alert-preview')).toHaveText('Tells you when AAPL trades above 140.');
    await expect(dialog(page)).toContainText('Last 150.20. It is already above this, so it fires on the next quote.');
    await save(page);
    await expect(dialog(page)).toHaveCount(0);
    expect(await sent(page)).toEqual([{ PriceAbove: { symbol: 'AAPL', threshold: 140 } }]);
    await expect(page.getByTestId('alert-item')).toContainText('AAPL price above 140');
  });

  for (const [condition, fields, rule, text] of [
    ['price_below', { symbol: 'AAPL', value: '90.5' }, { PriceBelow: { symbol: 'AAPL', threshold: 90.5 } }, 'AAPL price below 90.5'],
    ['pct_change', { symbol: 'AAPL', value: '2.5', window: '900' }, { PctChange: { symbol: 'AAPL', pct: 2.5, window_secs: 900 } }, 'AAPL moves 2.5% within 15 minutes'],
    ['vwap_cross', { symbol: 'AAPL' }, { VwapCross: { symbol: 'AAPL' } }, 'AAPL price at VWAP'],
    ['daily_pnl', { value: '-5000' }, { DailyPnl: { threshold: -5000 } }, 'Daily P&L below -5000'],
    ['news_keyword', { keyword: 'buyback', symbols: 'tcs.ns, infy.ns' }, { NewsKeyword: { pattern: 'buyback', symbols: ['TCS.NS', 'INFY.NS'] } }, 'News mentions “buyback” for TCS.NS, INFY.NS'],
  ] as const) {
    test(`makes a ${condition.replace('_', ' ')} rule`, async ({ page }) => {
      await page.getByTestId('alert-condition-select').selectOption(condition);
      const given = fields as Record<string, string>;
      if (given.symbol) await page.getByTestId('alert-symbol-input').fill(given.symbol);
      if (given.value) await page.getByTestId('alert-value-input').fill(given.value);
      if (given.window) await page.getByTestId('alert-window-select').selectOption(given.window);
      if (given.keyword) await page.getByTestId('alert-keyword-input').fill(given.keyword);
      if (given.symbols) await page.getByTestId('alert-news-symbols').fill(given.symbols);
      await save(page);
      await expect(dialog(page)).toHaveCount(0);
      expect(await sent(page)).toEqual([rule]);
      await expect(page.getByTestId('alert-item')).toContainText(text);
    });
  }

  test('shows what is missing below each field, goes to the first, and sends nothing', async ({ page }) => {
    await save(page);
    await expect(dialog(page)).toContainText('Enter a symbol.');
    await expect(dialog(page)).toContainText('Enter a price above zero.');
    await expect(page.getByTestId('alert-symbol-input')).toBeFocused();
    await expect(page.getByTestId('alert-symbol-input')).toHaveAttribute('aria-invalid', 'true');
    // Suggestions would lie over the messages.
    await expect(page.getByRole('listbox')).toHaveCount(0);
    await page.getByTestId('alert-symbol-input').fill('AAPL');
    await page.getByTestId('alert-value-input').fill('abc');
    await save(page);
    await expect(page.getByTestId('alert-value-input')).toBeFocused();
    await page.getByTestId('alert-value-input').fill('-3');
    await save(page);
    await expect(dialog(page)).toContainText('Enter a price above zero.');
    expect(await sent(page)).toEqual([]);
  });

  test('keeps what was typed when the app refuses it', async ({ page }) => {
    await fault(page, 'add_alert', { error: 'Could not subscribe to ZZZ', times: 1 });
    await page.getByTestId('alert-symbol-input').fill('ZZZ');
    await page.getByTestId('alert-value-input').fill('10');
    await save(page);
    await expect(page.getByTestId('alert-form-error')).toHaveText('Could not create the alert: Could not subscribe to ZZZ');
    await expect(page.getByTestId('alert-value-input')).toHaveValue('10');
    await save(page);
    await expect(dialog(page)).toHaveCount(0);
  });

  test('a suggested symbol can be clicked; Escape closes the suggestions first, then the form', async ({ page }) => {
    await page.getByTestId('alert-symbol-input').fill('sbi');
    await page.getByRole('option', { name: /SBIN\.NS/ }).click();
    await expect(page.getByTestId('alert-symbol-input')).toHaveValue('SBIN.NS');
    await page.getByTestId('alert-symbol-input').fill('tcs');
    await expect(page.getByRole('listbox')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByRole('listbox')).toHaveCount(0);
    await expect(dialog(page)).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(dialog(page)).toHaveCount(0);
    await expect(page.getByTestId('create-alert-button')).toBeFocused();
  });
});

test.describe('Rules', () => {
  test('loading, then an empty list offers to create one', async ({ page }) => {
    await faultAtStart(page, 'get_alert_rules', { delayMs: 1500 });
    await page.goto('/');
    await expect(page.getByTestId('alerts-loading')).toBeVisible();
    await expect(page.getByTestId('alerts-panel')).toContainText('No alert rules yet.', { timeout: 8000 });
    await page.getByTestId('alerts-panel').getByRole('button', { name: 'Create an alert' }).click();
    await expect(dialog(page)).toBeVisible();
  });

  test('a list that cannot be read says why and recovers', async ({ page }) => {
    await faultAtStart(page, 'get_alert_rules', { error: 'alerts file unreadable' });
    await open(page);
    const panel = page.getByTestId('alerts-panel');
    await expect(panel.getByRole('alert')).toContainText('alerts file unreadable');
    await fault(page, 'get_alert_rules', null);
    await panel.getByRole('button', { name: 'Try again' }).click();
    await expect(panel).toContainText('No alert rules yet.');
  });
});

test.describe('History of fired alerts', () => {
  test.beforeEach(async ({ page }) => { await open(page); });

  test('keeps what fired, with the time and zone, newest first, across a reload', async ({ page }) => {
    await history(page);
    await expect(page.getByTestId('alerts-panel')).toContainText('No alert has fired yet.');
    await fire(page, 'alert_1', 'AAPL price above 140.00');
    await fire(page, 'alert_2', 'TCS.NS price below 90.00');
    const entries = page.getByTestId('alert-fired');
    await expect(entries).toHaveCount(2);
    await expect(entries.first()).toContainText('TCS.NS price below 90.00');
    await expect(entries.first()).toContainText(/\d{2}:\d{2}:\d{2} \S+/);
    await expect(entries.first()).toContainText('The rule has since been deleted');
    await page.reload();
    await page.waitForLoadState('networkidle');
    await history(page);
    await expect(page.getByTestId('alert-fired')).toHaveCount(2);
  });

  test('automation reports arrive the same way and are not alerts', async ({ page }) => {
    await fire(page, 'auto_1', 'Automation `Nightly`: no-op: signal=0', 'Info');
    await history(page);
    await expect(page.getByTestId('alert-fired')).toHaveCount(0);
  });

  test('clearing asks first, with Cancel focused', async ({ page }) => {
    await fire(page, 'alert_1', 'AAPL price above 140.00');
    await history(page);
    await page.getByTestId('alerts-clear-history').click();
    await expect(page.getByRole('alertdialog')).toContainText('cannot be undone');
    await expect(page.getByTestId('confirm-cancel')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('alert-fired')).toHaveCount(1);
    await page.getByTestId('alerts-clear-history').click();
    await page.getByTestId('confirm-accept').click();
    await expect(page.getByTestId('alert-fired')).toHaveCount(0);
  });

  test('a notification for a fired alert opens the history, from wherever you are', async ({ page }) => {
    await page.getByTestId('tab-ml').click();
    await fire(page, 'alert_1', 'AAPL price above 140.00');
    await page.getByTestId('notifications-open').click();
    await page.getByTestId('notification-item').filter({ hasText: 'AAPL price above' }).click();
    await expect(page.getByTestId('alert-fired')).toBeVisible();
  });

  test('the tabs are worked with the arrow keys', async ({ page }) => {
    await page.getByTestId('alerts-tab-rules').focus();
    await page.keyboard.press('ArrowRight');
    await expect(page.getByTestId('alerts-tab-history')).toHaveAttribute('aria-selected', 'true');
  });
});

test.describe('Fired alerts in tiles', () => {
  test.use({ storageState: { cookies: [], origins: [] }, viewport: { width: 1500, height: 900 } });

  test('a notification brings back a closed Alerts tile', async ({ page }) => {
    await open(page);
    await page.getByTestId('tile-close-alerts').click();
    await fire(page, 'alert_1', 'AAPL price above 140.00');
    await page.getByTestId('notifications-open').click();
    await page.getByTestId('notification-item').filter({ hasText: 'AAPL price above' }).click();
    await expect(page.getByTestId('tile-alerts')).toBeVisible();
    await expect(page.getByTestId('alert-fired')).toBeVisible();
  });
});

for (const scheme of ['light', 'dark'] as const) {
  test(`alerts pass the accessibility checks, ${scheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    await open(page);
    const found: string[] = [...await violations(page)];
    await create(page);
    await save(page);
    found.push(...await violations(page));
    await page.getByTestId('alert-symbol-input').fill('AAPL');
    await page.getByTestId('alert-symbol-input').press('Tab');
    await page.getByTestId('alert-value-input').fill('10');
    await save(page);
    await fire(page, 'alert_1', 'AAPL price above 10.00');
    found.push(...await violations(page));
    await history(page);
    found.push(...await violations(page));
    expect(found).toEqual([]);
  });
}
