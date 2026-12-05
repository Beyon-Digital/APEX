import { expect, test, type Page } from '@playwright/test';

const settings = (page: Page) => page.getByTestId('settings-panel');

async function open(page: Page) {
  await page.getByTestId('open-settings').click();
  await expect(settings(page)).toBeVisible();
}

test.describe('Settings page', () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test.beforeEach(async ({ page }) => {
    await page.goto('/');
    await page.waitForLoadState('networkidle');
  });

  test('takes the place of the workspace and leaves the sidebar usable', async ({ page }) => {
    await open(page);
    await expect(page.getByRole('heading', { level: 1, name: 'Settings' })).toBeFocused();
    await expect(page.getByTestId('focus-layout')).toBeHidden();
    await expect(page.getByTestId('open-settings')).toHaveAttribute('aria-current', 'page');
    await expect(page.getByTestId('tab-chart')).not.toHaveAttribute('aria-current', 'page');

    const sidebar = (await page.getByTestId('sidebar').boundingBox())!;
    const panel = (await settings(page).boundingBox())!;
    expect(panel.x).toBeGreaterThanOrEqual(sidebar.x + sidebar.width - 1);
    expect(Math.round(panel.x + panel.width)).toBe(1280);
  });

  test('choosing a section in the sidebar leaves settings', async ({ page }) => {
    await open(page);
    await page.getByTestId('tab-news').click();
    await expect(settings(page)).toHaveCount(0);
    await expect(page.getByTestId('tab-news')).toHaveAttribute('aria-current', 'page');
    await expect(page.getByTestId('focus-layout')).toBeVisible();
  });

  test('Back returns to the workspace as it was and puts focus where it came from', async ({ page }) => {
    await page.getByTestId('order-quantity-input').fill('37');
    await open(page);
    await page.getByRole('button', { name: 'Close settings' }).click();
    await expect(settings(page)).toHaveCount(0);
    await expect(page.getByTestId('order-quantity-input')).toHaveValue('37');
    await expect(page.getByTestId('open-settings')).toBeFocused();
  });

  test('unsaved edits are still there on return, and can be discarded', async ({ page }) => {
    await open(page);
    await page.getByTestId('settings-tab-trading').click();
    const limit = page.getByTestId('settings-max-daily-loss');
    const saved = await limit.inputValue();
    await expect(page.getByTestId('settings-unsaved')).toHaveCount(0);

    await limit.fill('1234');
    await expect(page.getByTestId('settings-unsaved')).toBeVisible();
    await page.getByTestId('tab-chart').click();
    await open(page);
    await expect(limit).toHaveValue('1234');

    await page.getByTestId('settings-discard').click();
    await expect(limit).toHaveValue(saved);
    await expect(page.getByTestId('settings-unsaved')).toHaveCount(0);
  });

  test('discarding puts a previewed theme back', async ({ page }) => {
    await open(page);
    await page.getByTestId('settings-tab-general').click();
    const isDark = () => page.evaluate(() => document.documentElement.classList.contains('dark'));
    const before = await isDark();
    await page.getByTestId('settings-theme').selectOption(before ? 'light' : 'dark');
    await expect.poll(isDark).toBe(!before);
    await page.getByTestId('settings-discard').click();
    await expect.poll(isDark).toBe(before);
  });

  test('showing the Copilot or switching view leaves settings, so the change is seen', async ({ page }) => {
    await open(page);
    await page.getByTestId('copilot-launch').click();
    await expect(settings(page)).toHaveCount(0);

    await open(page);
    await page.getByTestId('view-mode-toggle').click();
    await expect(settings(page)).toHaveCount(0);
  });

  test('asking the palette for a panel leaves settings', async ({ page }) => {
    await page.getByTestId('view-mode-toggle').click();
    await open(page);
    await page.keyboard.press('Control+k');
    await page.getByTestId('palette-input').fill('show positions');
    await page.keyboard.press('Enter');
    await expect(settings(page)).toHaveCount(0);
  });

  test('tiles keep their places through a visit', async ({ page }) => {
    await page.getByTestId('view-mode-toggle').click();
    const tiles = page.locator('.react-grid-item');
    await expect(tiles.first()).toBeVisible();
    const places = () => tiles.evaluateAll((all) => all.map((tile) => {
      const box = tile.getBoundingClientRect();
      return [box.x, box.y, box.width, box.height].map(Math.round).join(',');
    }));
    // The grid animates into place after the view switch.
    await page.waitForTimeout(500);
    const before = await places();

    await open(page);
    await expect(tiles.first()).toBeHidden();
    await page.getByRole('button', { name: 'Close settings' }).click();
    await expect(tiles.first()).toBeVisible();
    await expect.poll(places).toEqual(before);
  });
});

test.describe('Settings page on a phone-sized screen', () => {
  test.use({ viewport: { width: 375, height: 740 } });

  test('the sections sit above the settings, which keep the width', async ({ page }) => {
    await page.goto('/');
    await page.waitForLoadState('networkidle');
    await open(page);
    await page.getByTestId('settings-tab-trading').click();
    const nav = (await page.getByTestId('settings-tab-trading').boundingBox())!;
    const pane = (await page.getByTestId('settings-pane-trading').boundingBox())!;
    expect(pane.y).toBeGreaterThanOrEqual(nav.y + nav.height);
    expect(pane.width).toBeGreaterThanOrEqual(300);
    expect(await page.getByTestId('settings-pane-trading').evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
    await expect(page.getByTestId('save-app-settings')).toBeInViewport({ ratio: 1 });
  });
});
