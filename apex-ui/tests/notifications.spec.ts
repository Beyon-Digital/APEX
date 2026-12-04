import { expect, test, type Page } from '@playwright/test';

const toasts = (page: Page) => page.locator('[data-sonner-toast]');
const bell = (page: Page) => page.getByTestId('notifications-open');

type Hooks = { __apexMock: { rejectOrder: (symbol: string, reason: string) => void; fillOrder: (symbol: string) => void } };

test.describe('Notifications', () => {
  test.beforeEach(async ({ page }) => {
    await page.goto('/');
    await page.waitForLoadState('networkidle');
    await expect(bell(page)).toBeVisible();
  });

  test('starts empty and does not replay what already happened', async ({ page }) => {
    await bell(page).click();
    await expect(page.getByTestId('notifications-list')).toContainText('Nothing yet');
    await expect(toasts(page)).toHaveCount(0);
  });

  test('a rejected order says why, stays in the list and leads to the orders', async ({ page }) => {
    await page.evaluate(() => (window as unknown as Hooks).__apexMock.rejectOrder('INFY.NS', 'Insufficient funds'));
    await expect(toasts(page).filter({ hasText: 'INFY.NS' })).toContainText('Insufficient funds', { timeout: 8000 });
    await expect(page.getByTestId('notifications-unread')).toHaveText('1');

    await bell(page).click();
    const item = page.getByTestId('notification-item').filter({ hasText: 'INFY.NS' });
    await expect(item).toContainText('Order rejected');
    await expect(page.getByTestId('notifications-unread')).toHaveCount(0);
    await item.click();
    await expect(page.getByTestId('tab-blotter')).toHaveAttribute('aria-current', 'page');
  });

  test('a fill is announced once', async ({ page }) => {
    await page.evaluate(() => (window as unknown as Hooks).__apexMock.fillOrder('TCS.NS'));
    await expect(toasts(page).filter({ hasText: 'TCS.NS' })).toContainText('Order filled', { timeout: 8000 });
    await page.waitForTimeout(3500); // the next read must not repeat it
    await bell(page).click();
    await expect(page.getByTestId('notification-item').filter({ hasText: 'TCS.NS' })).toHaveCount(1);
  });

  test('the kill switch result and the halt are announced at once', async ({ page }) => {
    await page.getByTestId('kill-switch').click();
    await expect(toasts(page).filter({ hasText: 'Kill switch used' })).toBeVisible();
    await expect(page.getByTestId('risk-state')).toContainText('Halted', { timeout: 1500 });
    await bell(page).click();
    await expect(page.getByTestId('notification-item').filter({ hasText: 'Trading halted' }).first()).toBeVisible();
  });

  test('the list can be cleared', async ({ page }) => {
    await page.getByTestId('kill-switch').click();
    await bell(page).click();
    await page.getByTestId('notifications-clear').click();
    await expect(page.getByTestId('notifications-list')).toContainText('Nothing yet');
  });
});
