import { expect, test, type Page } from '@playwright/test';

test.use({ storageState: { cookies: [], origins: [] }, viewport: { width: 1500, height: 900 } });

const tile = (page: Page, id: string) => page.getByTestId(`tile-${id}`);
const open = async (page: Page) => {
  await page.goto('/');
  await page.waitForLoadState('networkidle');
  await expect(page.getByTestId('tile-area')).toBeVisible();
};
const undo = (page: Page) => page.locator('[data-sonner-toast]').getByRole('button', { name: 'Undo' });

test.describe('A layout for each area', () => {
  test('moving to another area shows its panels, and coming back finds yours as you left them', async ({ page }) => {
    await open(page);
    await expect(tile(page, 'positions')).toBeVisible();
    await page.getByTestId('tile-close-positions').click();

    await page.getByTestId('tab-news').click();
    await expect(tile(page, 'news')).toBeVisible();
    await expect(tile(page, 'analytics')).toBeVisible();
    await expect(tile(page, 'orders')).toHaveCount(0);

    await page.getByTestId('tab-chart').click();
    await expect(tile(page, 'orders')).toBeVisible();
    await expect(tile(page, 'positions')).toHaveCount(0);
    await expect(tile(page, 'news')).toHaveCount(0);
  });

  test('the area and every layout survive a reload', async ({ page }) => {
    await open(page);
    await page.getByTestId('tab-health').click();
    await page.getByTestId('tile-close-blotter').click();
    await page.reload();
    await page.waitForLoadState('networkidle');

    await expect(tile(page, 'health')).toBeVisible();
    await expect(tile(page, 'blotter')).toHaveCount(0);
    await expect(page.getByTestId('tab-health')).toHaveAttribute('aria-current', 'page');
    await page.getByTestId('tab-chart').click();
    await expect(tile(page, 'orders')).toBeVisible();
  });

  test('a layout saved before areas existed becomes the Trade layout', async ({ page }) => {
    await page.goto('/');
    await page.evaluate(() => localStorage.setItem('workspace-storage', JSON.stringify({ state: { viewMode: 'tiles', tiles: [{ i: 'chart', x: 0, y: 0, w: 12, h: 14 }] }, version: 0 })));
    await open(page);
    await expect(tile(page, 'chart')).toBeVisible();
    await expect(tile(page, 'orders')).toHaveCount(0);
    await page.getByTestId('tab-automations').click();
    await expect(tile(page, 'automations')).toBeVisible();
  });

  test('the Copilot comes with you', async ({ page }) => {
    await open(page);
    await page.getByTestId('copilot-launch').click();
    await expect(tile(page, 'copilot')).toBeVisible();
    await page.getByTestId('tab-news').click();
    await expect(tile(page, 'copilot')).toBeVisible();
    await page.getByTestId('copilot-launch').click();
    await page.getByTestId('tab-chart').click();
    await expect(tile(page, 'copilot')).toHaveCount(0);
  });
});

test.describe('Undo', () => {
  test('a closed tile comes back where it was', async ({ page }) => {
    await open(page);
    const before = await tile(page, 'chart').getAttribute('data-w');
    await page.getByTestId('tile-close-chart').click();
    await expect(tile(page, 'chart')).toHaveCount(0);
    await undo(page).click();
    await expect(tile(page, 'chart')).toHaveAttribute('data-w', before!);
  });

  test('applying a preset can be taken back, even after moving to another area', async ({ page }) => {
    await open(page);
    await page.getByTestId('tiles-preset-monitor').click();
    await expect(tile(page, 'health')).toBeVisible();
    await page.getByTestId('tab-news').click();
    await undo(page).click();
    await page.getByTestId('tab-chart').click();
    await expect(tile(page, 'orders')).toBeVisible();
    await expect(tile(page, 'health')).toHaveCount(0);
  });
});
