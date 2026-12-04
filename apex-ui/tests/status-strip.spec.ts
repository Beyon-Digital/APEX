import { expect, test, type Page } from '@playwright/test';

const strip = (page: Page) => page.getByTestId('status-strip');

async function arm(page: Page) {
  await page.getByTestId('live-arm-toggle').click();
  await page.getByTestId('confirm-accept').click();
}

test.describe('Status strip', () => {
  test.beforeEach(async ({ page }) => {
    await page.goto('/');
    await page.waitForLoadState('networkidle');
  });

  test('sits at the top and says what mode, risk, data and automations are doing', async ({ page }) => {
    expect((await strip(page).boundingBox())!.y).toBeLessThan(2);
    await expect(page.getByTestId('trading-mode')).toHaveText('Paper');
    await expect(page.getByTestId('risk-state')).toContainText('Risk OK');
    await expect(page.getByTestId('feed-status')).toContainText(/Data (live|stale)|No data yet/);
    await expect(page.getByTestId('running-count')).toContainText('0 running');
  });

  test('a live account is unmistakable', async ({ page }) => {
    await page.getByTestId('order-broker-select').selectOption('zerodha');
    await expect(page.getByTestId('trading-mode')).toHaveText('Live · Zerodha Kite');
    await expect(page.getByTestId('trading-mode')).toHaveAttribute('data-mode', 'live');
  });

  test('arming live trading asks first; disarming is one click', async ({ page }) => {
    const toggle = page.getByTestId('live-arm-toggle');
    await toggle.click();
    await expect(page.getByRole('alertdialog')).toContainText('real market');
    await page.getByTestId('confirm-cancel').click();
    await expect(toggle).toContainText('Live off');

    await arm(page);
    await expect(toggle).toContainText('Live armed');
    await toggle.click();
    await expect(toggle).toContainText('Live off');
    await expect(page.getByRole('alertdialog')).toHaveCount(0);
  });

  test('the arm button in the order ticket asks too', async ({ page }) => {
    await page.getByTestId('order-broker-select').selectOption('zerodha');
    await page.getByTestId('order-arm-live').click();
    await expect(page.getByRole('alertdialog')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('live-arm-toggle')).toContainText('Live off');
  });

  test('a halt shows its reason and is only cleared after confirming', async ({ page }) => {
    await page.getByTestId('kill-switch').click();
    await expect(page.getByTestId('risk-state')).toContainText('Halted');
    await expect(page.getByTestId('risk-state')).toContainText('kill switch');

    await page.getByTestId('risk-reset').click();
    await expect(page.getByRole('alertdialog')).toContainText('allows orders again');
    await page.getByTestId('confirm-cancel').click();
    await expect(page.getByTestId('risk-state')).toContainText('Halted');

    await page.getByTestId('risk-reset').click();
    await page.getByTestId('confirm-accept').click();
    await expect(page.getByTestId('risk-state')).toContainText('Risk OK');
  });

  test('counts what is running and takes you there', async ({ page }) => {
    await page.evaluate(() => (window as unknown as { __apexMock: { createAutomationAsCopilot: (n: string) => string } }).__apexMock.createAutomationAsCopilot('Nightly'));
    await expect(page.getByTestId('running-count')).toContainText('1 running', { timeout: 8000 });
    await page.getByTestId('running-count').click();
    await expect(page.getByTestId('tab-automations')).toHaveAttribute('aria-current', 'page');
  });
});

test.describe('Status strip at 1280px', () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test('a halt on a live account shows its whole reason, clear of the Kill button', async ({ page }) => {
    await page.goto('/');
    await page.waitForLoadState('networkidle');
    await page.getByTestId('order-broker-select').selectOption('zerodha');
    await page.getByTestId('kill-switch').click();
    const reason = page.getByTestId('risk-state').locator('span');
    await expect(reason).toHaveText('Halted by the kill switch');
    expect(await reason.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
    const kill = (await page.getByTestId('kill-switch').boundingBox())!;
    const state = (await page.getByTestId('risk-state').boundingBox())!;
    expect(state.x).toBeGreaterThanOrEqual(kill.x + kill.width);
    await expect(page.getByTestId('risk-reset')).toBeInViewport({ ratio: 1 });
    await expect(page.getByTestId('notifications-open')).toBeInViewport({ ratio: 1 });
  });
});
