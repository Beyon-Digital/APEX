import { expect, test, type Page } from '@playwright/test';

const AREAS: [string, string[]][] = [
  ['trade', ['chart', 'blotter', 'book']],
  ['research', ['market', 'scanner', 'news', 'analytics', 'graph', 'notebook', 'data']],
  ['build', ['strategy', 'backtest', 'ml']],
  ['run', ['automations']],
  ['monitor', ['activity', 'health']],
];

const sidebar = (page: Page) => page.getByTestId('sidebar');
const width = async (page: Page) => Math.round((await sidebar(page).boundingBox())!.width);

test.describe('Sidebar navigation', () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test.beforeEach(async ({ page }) => {
    await page.goto('/');
    await page.waitForLoadState('networkidle');
  });

  test('groups every section under the job it belongs to', async ({ page }) => {
    await expect(sidebar(page).getByRole('heading')).toHaveText(['Trade', 'Research', 'Build', 'Run', 'Monitor']);
    for (const [area, tabs] of AREAS) {
      for (const tab of tabs) {
        await expect(page.getByTestId(`area-${area}`).getByTestId(`tab-${tab}`)).toHaveCount(1);
      }
    }
    expect(await width(page)).toBe(260);
  });

  test('marks the section being shown', async ({ page }) => {
    await page.getByTestId('tab-news').click();
    await expect(page.getByTestId('tab-news')).toHaveAttribute('aria-current', 'page');
    await expect(page.getByTestId('tab-chart')).not.toHaveAttribute('aria-current', 'page');
  });

  test('settings, the Copilot and the view switch stay in view', async ({ page }) => {
    for (const id of ['open-settings', 'copilot-launch', 'view-mode-toggle', 'sidebar-toggle']) {
      await expect(page.getByTestId(id)).toBeInViewport({ ratio: 1 });
    }
  });

  test('collapses to the five areas, remembers it, and reopens from an area', async ({ page }) => {
    await page.getByTestId('sidebar-toggle').click();
    await expect.poll(() => width(page)).toBeLessThan(80);
    await expect(page.getByTestId('tab-news')).toBeHidden();
    await expect(page.getByRole('button', { name: 'Research' })).toBeVisible();

    await page.reload();
    await expect.poll(() => width(page)).toBeLessThan(80);

    await page.getByRole('button', { name: 'Research' }).click();
    await expect(page.getByTestId('tab-news')).toBeVisible();
  });

  test('Ctrl+B toggles it from the keyboard', async ({ page }) => {
    await page.keyboard.press('Control+b');
    await expect.poll(() => width(page)).toBeLessThan(80);
    await page.keyboard.press('Control+b');
    await expect.poll(() => width(page)).toBe(260);
  });
});

test.describe('Sidebar on a narrow window', () => {
  test.use({ viewport: { width: 1100, height: 720 } });

  test('starts collapsed', async ({ page }) => {
    await page.goto('/');
    await expect.poll(() => width(page)).toBeLessThan(80);
  });
});
