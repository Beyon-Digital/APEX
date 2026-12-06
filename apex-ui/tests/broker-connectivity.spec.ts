import { test, expect } from '@playwright/test';

test.describe('Broker connectivity settings', () => {
  test.beforeEach(async ({ page }) => {
    await page.goto('/');
    await page.waitForLoadState('networkidle');
  });

  test('should connect a live broker and use it as the active execution target', async ({ page }) => {
    await page.getByTestId('open-connections').click();

    await expect(page.getByTestId('connections-page')).toBeVisible({ timeout: 5000 });
    await page.getByTestId('connections-tab-orders').click();
    // Session tokens live under Orders, in an advanced section.
    await page.getByTestId('session-tokens-details').locator('summary').click();
    await expect(page.getByTestId('broker-settings-section')).toBeVisible();

    await page.getByTestId('broker-token-zerodha').fill('mock-zerodha-session-token');
    await page.getByTestId('broker-connect-zerodha').click();

    const zerodhaCard = page.getByTestId('broker-card-zerodha');
    await expect(zerodhaCard).toContainText(/connected/i, { timeout: 5000 });

    const activeBrokerSelect = page.getByTestId('active-broker-select');
    await activeBrokerSelect.selectOption('zerodha');
    // A live account is never chosen without being asked.
    await page.getByTestId('confirm-accept').click();
    await expect(activeBrokerSelect).toHaveValue('zerodha');

    await page.getByRole('button', { name: 'Close connections' }).click();

    const orderBrokerSelect = page.getByTestId('order-broker-select');
    await expect(orderBrokerSelect).toHaveValue('zerodha');
  });
});
