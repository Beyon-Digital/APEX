import { expect, test, type Page } from '@playwright/test';

const tile = (page: Page, id: string) => page.getByTestId(`tile-${id}`);
const symbolIn = (page: Page, id: string) => tile(page, id).getByTestId('candle-chart').locator('span').first();
const select = (page: Page, symbol: string) => page.getByTestId(`watchlist-item-${symbol}`).locator('td').first().click();

async function addAnother(page: Page, type: 'chart' | 'book') {
  await page.getByTestId('tiles-add-menu').click();
  await page.getByTestId(`tiles-add-another-${type}`).click();
}

test.describe('More than one of a panel', () => {
  test.use({ viewport: { width: 1600, height: 900 } });

  test.beforeEach(async ({ page }) => {
    await page.addInitScript(() => {
      if (sessionStorage.getItem('seeded')) return;
      localStorage.setItem('workspace-storage', JSON.stringify({ state: { viewMode: 'tiles' }, version: 0 }));
      sessionStorage.setItem('seeded', '1');
    });
    await page.goto('/');
    await page.waitForLoadState('networkidle');
    await select(page, 'RELIANCE.NS');
  });

  test('a second chart keeps its symbol while the first follows the selection', async ({ page }) => {
    await addAnother(page, 'chart');
    await expect(page.getByRole('group', { name: 'Chart 2' })).toBeVisible();
    await expect(tile(page, 'chart:2').getByTestId('tile-symbol-chart:2')).toHaveText('RELIANCE.NS');

    await select(page, 'TCS.NS');
    await expect(symbolIn(page, 'chart')).toHaveText('TCS.NS');
    await expect(symbolIn(page, 'chart:2')).toHaveText('RELIANCE.NS');
  });

  test('a tile can be pinned and set free again', async ({ page }) => {
    await page.getByRole('button', { name: 'Keep Chart on RELIANCE.NS' }).click();
    await select(page, 'TCS.NS');
    await expect(symbolIn(page, 'chart')).toHaveText('RELIANCE.NS');

    await page.getByRole('button', { name: 'Let Chart follow the selected symbol' }).click();
    await expect(symbolIn(page, 'chart')).toHaveText('TCS.NS');
    await expect(tile(page, 'chart').getByTestId('tile-symbol-chart')).toHaveCount(0);
  });

  test('instances and their symbols survive a reload', async ({ page }) => {
    await addAnother(page, 'chart');
    await select(page, 'TCS.NS');
    await addAnother(page, 'chart');
    await page.reload();
    await page.waitForLoadState('networkidle');
    await expect(symbolIn(page, 'chart:2')).toHaveText('RELIANCE.NS');
    await expect(symbolIn(page, 'chart:3')).toHaveText('TCS.NS');
  });

  test('closing an instance can be undone, pin and all', async ({ page }) => {
    await addAnother(page, 'chart');
    await select(page, 'TCS.NS');
    await page.getByRole('button', { name: 'Close Chart 2' }).click();
    await expect(tile(page, 'chart:2')).toHaveCount(0);
    await page.getByRole('button', { name: 'Undo' }).click();
    await expect(symbolIn(page, 'chart:2')).toHaveText('RELIANCE.NS');
  });

  test('the sidebar goes to the chart that is there instead of adding one', async ({ page }) => {
    await addAnother(page, 'chart');
    await page.getByTestId('tab-chart').click();
    await expect(page.locator('[data-testid^="tile-chart"][role="group"]')).toHaveCount(2);

    // With the first one closed, the section is the one that is left.
    await page.getByRole('button', { name: 'Close Chart', exact: true }).click();
    await page.getByTestId('tab-chart').click();
    await expect(page.locator('[data-testid^="tile-chart"][role="group"]')).toHaveCount(1);
  });

  test('the command palette offers another chart or order book', async ({ page }) => {
    await page.keyboard.press('Control+k');
    await page.getByTestId('palette-input').fill('another order book');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('group', { name: 'Order book', exact: true })).toBeVisible();
    await page.keyboard.press('Control+k');
    await page.getByTestId('palette-input').fill('another order book');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('group', { name: 'Order book 2' })).toBeVisible();
  });

  test('the panel menu works from the keyboard and closes with Escape', async ({ page }) => {
    await page.getByTestId('tiles-add-menu').focus();
    await page.keyboard.press('Enter');
    await expect(page.getByRole('menu')).toBeVisible();
    await page.keyboard.press('ArrowDown');
    await expect(page.getByRole('menuitem').nth(1)).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(page.getByRole('menu')).toHaveCount(0);
    await expect(page.getByTestId('tiles-add-menu')).toBeFocused();
  });

  test('tile headers are written in sentence case, with real icons', async ({ page }) => {
    const header = page.getByTestId('tile-header-orders');
    expect(await header.getByText('Order ticket').evaluate((el) => getComputedStyle(el).textTransform)).toBe('none');
    await expect(header.getByRole('button', { name: 'Close Order ticket' }).locator('svg')).toHaveCount(1);
  });
});
