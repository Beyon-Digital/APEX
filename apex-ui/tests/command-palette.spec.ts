import { expect, test, type Page } from '@playwright/test';

test.use({ viewport: { width: 1440, height: 900 } });

const open = async (page: Page) => {
  await page.goto('/');
  await page.waitForLoadState('networkidle');
};
const palette = (page: Page) => page.getByTestId('command-palette');
const search = (page: Page) => page.getByTestId('palette-input');
const entries = (page: Page) => palette(page).getByRole('option');
const show = async (page: Page, query = '') => {
  await page.keyboard.press('Control+k');
  await expect(search(page)).toBeFocused();
  if (query) await search(page).fill(query);
};
const chartSymbol = (page: Page) => page.getByTestId('candle-chart').locator('span').first();

test.describe('Command palette', () => {
  test('Ctrl+K opens it even while typing elsewhere, and Escape puts you back', async ({ page }) => {
    await open(page);
    const field = page.getByTestId('command-bar-input');
    await field.click();
    await page.keyboard.press('Control+k');
    await expect(search(page)).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(palette(page)).toHaveCount(0);
    await expect(field).toBeFocused();
  });

  test('it opens from a button too', async ({ page }) => {
    await open(page);
    await page.getByTestId('open-palette').click();
    await expect(search(page)).toBeFocused();
  });

  test('sections are listed under the five areas', async ({ page }) => {
    await open(page);
    await show(page);
    for (const heading of ['Trade', 'Research', 'Build', 'Run', 'Monitor', 'Actions', 'Settings']) {
      await expect(palette(page).locator('[cmdk-group-heading]', { hasText: new RegExp(`^${heading}$`) })).toBeVisible();
    }
  });

  test('typing a section name and pressing Enter goes there', async ({ page }) => {
    await open(page);
    await show(page, 'news');
    await page.keyboard.press('Enter');
    await expect(palette(page)).toHaveCount(0);
    await expect(page.getByTestId('tab-news')).toHaveAttribute('aria-current', 'page');
  });

  test('a symbol found by name opens on the chart', async ({ page }) => {
    await open(page);
    await page.getByTestId('tab-health').click();
    await show(page, 'tesla');
    await expect(entries(page).first()).toContainText('TSLA');
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('tab-chart')).toHaveAttribute('aria-current', 'page');
    await expect(chartSymbol(page)).toHaveText('TSLA');
  });

  test('text that matches nothing says so, and Enter does nothing', async ({ page }) => {
    await open(page);
    await show(page, 'qqqzzz');
    await expect(palette(page)).toContainText('No matches');
    await page.keyboard.press('Enter');
    await expect(palette(page)).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(chartSymbol(page)).toHaveText('RELIANCE.NS');
  });

  test('arming from the palette asks first', async ({ page }) => {
    await open(page);
    await show(page, 'arm live');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('alertdialog')).toContainText('Arm live trading?');
    await page.getByTestId('confirm-cancel').click();
    await expect(page.getByTestId('live-arm-toggle')).toHaveAttribute('aria-pressed', 'false');
  });

  test('a reopened palette never shows the last search, which would swallow what is typed next', async ({ page }) => {
    await open(page);
    await show(page, 'kill');
    await page.keyboard.press('Escape');
    await expect(palette(page)).toHaveCount(0);
    // Every value the field holds from the moment it is back on the page.
    await page.evaluate(() => {
      const seen: string[] = [];
      (window as unknown as { __paletteValues: string[] }).__paletteValues = seen;
      const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!;
      Object.defineProperty(HTMLInputElement.prototype, 'value', {
        ...descriptor,
        set(this: HTMLInputElement, next: string) {
          if (this.dataset.testid === 'palette-input') seen.push(next);
          descriptor.set!.call(this, next);
        },
      });
      new MutationObserver(() => {
        const input = document.querySelector<HTMLInputElement>('[data-testid="palette-input"]');
        if (input) seen.push(input.value);
      }).observe(document.body, { childList: true, subtree: true });
    });
    await show(page);
    await expect(search(page)).toHaveValue('');
    const values = await page.evaluate(() => (window as unknown as { __paletteValues: string[] }).__paletteValues);
    expect(values.filter(Boolean)).toEqual([]);
  });

  test('the kill switch asks first, because a search result is easy to hit by mistake', async ({ page }) => {
    await open(page);
    await show(page, 'kill');
    await page.keyboard.press('Enter');
    const confirm = page.getByRole('alertdialog');
    await expect(confirm).toContainText('cancel');
    await page.getByTestId('confirm-cancel').click();
    await expect(page.locator('[data-sonner-toast]')).toHaveCount(0);

    await show(page, 'kill');
    await page.keyboard.press('Enter');
    await page.getByTestId('confirm-accept').click();
    await expect(page.locator('[data-sonner-toast]').filter({ hasText: 'Kill switch used' })).toBeVisible();
  });

  test('layout and settings actions open what they name', async ({ page }) => {
    await open(page);
    await show(page, 'save layout');
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('layout-name-input')).toBeFocused();
    await page.getByTestId('layout-name-input').fill('Mine');
    await page.getByTestId('confirm-save-layout').click();

    await show(page, 'market data');
    await page.getByRole('option', { name: /Settings: Market data/ }).click();
    await expect(page.getByTestId('settings-pane-data')).toBeVisible();
  });

  test('the sidebar can be hidden from the palette', async ({ page }) => {
    await open(page);
    await expect(page.getByTestId('tab-news')).toBeVisible();
    await show(page, 'sidebar');
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('tab-news')).toHaveCount(0);
  });

  test('a panel without a sidebar entry can be added in tiled view', async ({ page }) => {
    await open(page);
    await page.getByTestId('view-mode-toggle').click();
    await page.getByTestId('tile-close-alerts').click();
    await expect(page.getByTestId('tile-alerts')).toHaveCount(0);
    await show(page, 'alerts');
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('tile-alerts')).toBeVisible();
  });

  test('it fits a narrow window', async ({ page }) => {
    await page.setViewportSize({ width: 375, height: 700 });
    await open(page);
    await show(page);
    const box = await palette(page).boundingBox();
    expect(box!.x).toBeGreaterThanOrEqual(0);
    expect(box!.x + box!.width).toBeLessThanOrEqual(375);
  });
});

test.describe('Command bar symbols', () => {
  const run = async (page: Page, text: string) => {
    const input = page.getByTestId('command-bar-input');
    await input.click();
    await input.fill(text);
    await input.press('Enter');
  };

  test('text that is not a symbol is refused instead of opening an empty chart', async ({ page }) => {
    await open(page);
    await run(page, 'QQQZZZ');
    await expect(page.getByTestId('command-bar-feedback')).toContainText('No symbol matches');
    await expect(chartSymbol(page)).toHaveText('RELIANCE.NS');
  });

  test('an exchange suffix can be left off', async ({ page }) => {
    await open(page);
    await run(page, 'SBIN');
    await expect(chartSymbol(page)).toHaveText('SBIN.NS');
  });

  test('a symbol outside the watchlist still opens', async ({ page }) => {
    await open(page);
    await run(page, 'TSLA');
    await expect(chartSymbol(page)).toHaveText('TSLA');
  });
});
