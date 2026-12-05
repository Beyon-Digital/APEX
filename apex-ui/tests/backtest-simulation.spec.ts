import { expect, test, type Page } from '@playwright/test';
import { calls, logCommands, mock, violations } from './tradeHelpers';

const SHORTING = 'from apex_sdk import Strategy, Signal\n\nclass S(Strategy):\n    def on_bar(self, symbol, bar):\n        self.emit(Signal(symbol, "short", 1.0))\n';

async function openBacktests(page: Page) {
  await page.goto('/');
  await page.getByTestId('tab-strategy').click();
  await page.getByTestId('strategy-backtest-setup').click();
}

async function run(page: Page) {
  await page.getByTestId('backtest-run').click();
  await expect(page.getByTestId('backtest-results')).toBeVisible();
}

const assumed = (page: Page, id: string) => page.getByTestId(`backtest-assumption-${id}`);
const requests = async (page: Page) => (await calls<{ request: { allow_short?: boolean } }>(page, 'run_strategy_backtest')).map((c) => c.request);

test.describe('A backtest on the simulator', () => {
  test('says it is a simulation and what it assumed', async ({ page }) => {
    await openBacktests(page);
    await run(page);
    await expect(page.getByTestId('backtest-simulated')).toContainText('Simulation');
    await expect(assumed(page, 'simulation')).toContainText('no order was sent');
    await expect(assumed(page, 'fill')).toContainText('open of the next bar');
    await expect(assumed(page, 'fees')).toContainText('3 basis points');
    await expect(assumed(page, 'fees')).toContainText('not modelled');
    await expect(assumed(page, 'fees')).toContainText('Indian statutory charges');
    await expect(assumed(page, 'slippage')).toContainText('2 basis points');
    await expect(assumed(page, 'short_selling')).toContainText('Not allowed');
    await expect(assumed(page, 'annualisation')).toContainText('250 trading days a year');
    await expect(page.getByTestId('backtest-warnings')).toContainText('no next bar');
    await expect(page.getByTestId('backtest-open-position')).toHaveCount(0);
  });

  test('sells short only when chosen, and says what a short strategy needs', async ({ page }) => {
    await logCommands(page);
    await openBacktests(page);
    await mock(page, 'writeStrategyAsCopilot', 'my_strategy.py', SHORTING);
    await expect(page.getByTestId('backtest-positions')).toHaveValue('long');
    await page.getByTestId('backtest-run').click();
    await expect(page.getByTestId('backtest-error')).toContainText('short selling is allowed');

    await page.getByTestId('backtest-positions').selectOption('long-short');
    await run(page);
    await expect(assumed(page, 'short_selling')).toContainText('Allowed');
    await expect(page.getByTestId('backtest-trades').getByRole('row').filter({ hasText: 'Buy' })).not.toHaveCount(0);
    expect((await requests(page)).map((r) => r.allow_short)).toEqual([false, true]);

    // A changed choice is a changed input.
    await page.getByTestId('backtest-positions').selectOption('long');
    await expect(page.getByTestId('backtest-stale')).toBeVisible();
  });

  test('says when a figure is not defined, and shows a position still open', async ({ page }) => {
    await openBacktests(page);
    await mock(page, 'setMockBacktest', {
      metrics: { sharpe_ratio: null, annualized_return_pct: null },
      open_position: {
        side: 'Sell', quantity: 10, entry_time: '2026-11-02T03:45:00Z', entry_price: 2500, mark_price: 2450, unrealized_pnl: 500,
      },
    });
    await run(page);
    await expect(page.getByTestId('backtest-sharpe')).toHaveText('Not defined');
    await expect(page.getByTestId('backtest-annualised')).toHaveText('Not defined');
    const open = page.getByTestId('backtest-open-position');
    await expect(open).toContainText('Short 10');
    await expect(open).toContainText('2,450.00');
    await expect(open).toContainText('+500.00');
  });

  for (const scheme of ['light', 'dark'] as const) {
    test(`the result passes the accessibility checks: ${scheme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
      await page.setViewportSize({ width: 1280, height: 800 });
      await openBacktests(page);
      await run(page);
      expect(await violations(page)).toEqual([]);
    });
  }

  test('the assumptions and warnings fit the smallest window', async ({ page }) => {
    await page.setViewportSize({ width: 1024, height: 700 });
    // A window this narrow starts with the sidebar hidden.
    await page.addInitScript(() => localStorage.setItem('apex.sidebar.collapsed', 'false'));
    await openBacktests(page);
    await run(page);
    for (const id of ['backtest-results', 'backtest-panel']) {
      const spill = await page.getByTestId(id).evaluate((el) => el.scrollWidth - el.clientWidth);
      expect(spill, id).toBeLessThanOrEqual(0);
    }
  });
});
