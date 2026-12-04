import { expect, test, type Page } from '@playwright/test';

const bodyBackground = (page: Page) => page.evaluate(() => getComputedStyle(document.body).backgroundColor);

test.describe('Design tokens', () => {
  test('follows the system colour scheme, light and dark', async ({ page }) => {
    await page.emulateMedia({ colorScheme: 'dark' });
    await page.goto('/');
    await expect(page.locator('html')).toHaveClass(/dark/);
    await expect.poll(() => bodyBackground(page)).toBe('rgb(26, 25, 23)');

    await page.emulateMedia({ colorScheme: 'light' });
    await expect(page.locator('html')).not.toHaveClass(/dark/);
    await expect.poll(() => bodyBackground(page)).toBe('rgb(250, 249, 247)');
  });

  test('uses the bundled fonts and asks no font host for anything', async ({ page }) => {
    const remote: string[] = [];
    page.on('request', (request) => {
      if (/fonts\.(googleapis|gstatic)\.com/.test(request.url())) remote.push(request.url());
    });
    await page.goto('/');
    await page.waitForLoadState('networkidle');
    expect(await page.evaluate(() => getComputedStyle(document.body).fontFamily)).toContain('Inter');
    await expect.poll(() => page.evaluate(() => document.fonts.check('14px Inter'))).toBe(true);
    expect(remote).toEqual([]);
  });

  test('settings offer System, Light and Dark, and no density switch', async ({ page }) => {
    await page.goto('/');
    await page.getByTestId('open-settings').click();
    await page.getByTestId('settings-tab-general').click();
    await expect(page.getByTestId('settings-theme').locator('option')).toHaveText(['Match the system', 'Light', 'Dark']);
    await expect(page.getByTestId('settings-density')).toHaveCount(0);

    await page.getByTestId('settings-theme').selectOption('dark');
    await expect(page.locator('html')).toHaveClass(/dark/);
  });

  test('keyboard focus is always visible, in the accent colour', async ({ page }) => {
    await page.emulateMedia({ colorScheme: 'light' });
    await page.goto('/');
    await page.getByTestId('command-bar-input').focus();
    await page.keyboard.press('Shift+Tab');
    await page.keyboard.press('Tab');
    const outline = await page.evaluate(() => {
      const style = getComputedStyle(document.activeElement as Element);
      return `${style.outlineStyle} ${style.outlineWidth} ${style.outlineColor}`;
    });
    expect(outline).toBe('solid 2px rgb(176, 80, 45)');
  });
});

test.describe('Nothing is cut off at 1280px', () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test('the watchlist shows every column and the tab bar keeps its buttons in view', async ({ page }) => {
    await page.goto('/');
    await page.waitForLoadState('networkidle');
    const overflow = await page.getByTestId('watchlist-sort-symbol').evaluate((th) => {
      const table = th.closest('table') as HTMLElement;
      return table.getBoundingClientRect().width - (table.parentElement as HTMLElement).clientWidth;
    });
    expect(overflow).toBeLessThanOrEqual(1);
    await expect(page.getByTestId('copilot-launch')).toBeInViewport({ ratio: 1 });
    await expect(page.getByTestId('view-mode-toggle')).toBeInViewport({ ratio: 1 });
  });
});
