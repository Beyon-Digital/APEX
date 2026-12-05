import { readFileSync } from 'node:fs';
import { expect, test, type Page } from '@playwright/test';

/** The smallest window the desktop app allows (tauri.conf.json). */
const SMALLEST = { width: 1024, height: 700 };

const SECTIONS = [
  'chart', 'blotter', 'book',
  'market', 'scanner', 'news', 'analytics', 'graph', 'notebook', 'data',
  'strategy', 'ml',
  'running', 'automations',
  'activity', 'health',
];

/**
 * Controls that are on screen but cannot be reached whole: cut off by the window, or by a box
 * that does not scroll. Anything reachable by scrolling counts as reachable.
 */
const cutOffControls = (page: Page) => page.evaluate(() => {
  const found: string[] = [];
  for (const el of document.querySelectorAll<HTMLElement>('button, input, select, textarea, [role="tab"]')) {
    const box = el.getBoundingClientRect();
    if (!box.width || !box.height || !el.checkVisibility({ visibilityProperty: true })) continue;
    // The ticker scrolls by on its own and the code editor manages its own hidden inputs.
    if (el.closest('[data-testid="ticker-tape"], .monaco-editor')) continue;
    let cut = '';
    let scrollsX = false;
    let scrollsY = false;
    for (let parent = el.parentElement; parent && !cut; parent = parent.parentElement) {
      const style = getComputedStyle(parent);
      const edge = parent.getBoundingClientRect();
      if (style.overflowX === 'auto' || style.overflowX === 'scroll') scrollsX = true;
      if (style.overflowY === 'auto' || style.overflowY === 'scroll') scrollsY = true;
      if (!scrollsX && style.overflowX === 'hidden' && (box.right > edge.right + 2 || box.left < edge.left - 2)) cut = 'sideways';
      if (!scrollsY && style.overflowY === 'hidden' && (box.bottom > edge.bottom + 2 || box.top < edge.top - 2)) cut = 'top or bottom';
    }
    if (!cut && !scrollsX && box.right > innerWidth + 1) cut = 'past the window edge';
    if (!cut && !scrollsY && box.bottom > innerHeight + 1) cut = 'below the window';
    if (cut) found.push(`${el.dataset.testid ?? el.getAttribute('aria-label') ?? el.textContent?.trim().slice(0, 30)}: ${cut}`);
  }
  if (document.documentElement.scrollWidth > innerWidth) found.push('the page scrolls sideways');
  return found;
});

async function start(page: Page, viewMode: 'focus' | 'tiles', sidebar: 'collapsed' | 'expanded') {
  await page.addInitScript(([mode, side]) => {
    if (sessionStorage.getItem('seeded')) return;
    localStorage.setItem('workspace-storage', JSON.stringify({ state: { viewMode: mode }, version: 0 }));
    localStorage.setItem('apex.sidebar.collapsed', String(side === 'collapsed'));
    sessionStorage.setItem('seeded', '1');
  }, [viewMode, sidebar]);
  await page.goto('/');
  await page.waitForLoadState('networkidle');
}

async function show(page: Page, section: string, sidebar: 'collapsed' | 'expanded') {
  if (sidebar === 'collapsed') await page.keyboard.press('Control+b');
  await page.getByTestId(`tab-${section}`).click();
  if (sidebar === 'collapsed') await page.keyboard.press('Control+b');
  await page.waitForLoadState('networkidle');
}

test('the desktop window can be made this small, and opens at a size a laptop can show', () => {
  const config = JSON.parse(readFileSync(new URL('../../apex-tauri/tauri.conf.json', import.meta.url), 'utf8'));
  const [main] = config.app.windows;
  expect({ width: main.minWidth, height: main.minHeight }).toEqual(SMALLEST);
  expect(main.width).toBeLessThanOrEqual(1440);
  expect(main.height).toBeLessThanOrEqual(900);
});

test.describe('At the smallest window', () => {
  test.use({ viewport: SMALLEST });

  for (const viewMode of ['focus', 'tiles'] as const) {
    for (const sidebar of ['collapsed', 'expanded'] as const) {
      test(`every control is reachable: ${viewMode} view, sidebar ${sidebar}`, async ({ page }) => {
        test.slow();
        await start(page, viewMode, sidebar);
        const problems: Record<string, string[]> = {};
        for (const section of SECTIONS) {
          await show(page, section, sidebar);
          // Panels settle after they load: only what stays cut off counts.
          await expect.poll(() => cutOffControls(page), { timeout: 3000 }).toEqual([])
            .catch(async () => { problems[section] = await cutOffControls(page); });
        }
        expect(problems).toEqual({});
      });
    }
  }

  for (const type of ['MARKET', 'LIMIT']) {
    test(`the order button is in view beside the chart for a ${type.toLowerCase()} order`, async ({ page }) => {
      await start(page, 'focus', 'collapsed');
      await page.getByTestId('order-type-select').selectOption(type);
      await expect(page.getByTestId('order-submit-button')).toBeInViewport({ ratio: 1 });
    });
  }

  test('the default tiles give the watchlist room for every column', async ({ page }) => {
    await start(page, 'tiles', 'collapsed');
    const table = page.getByTestId('watchlist-panel').locator('table');
    await expect(table).toBeVisible();
    const overflow = await table.evaluate((el) => el.getBoundingClientRect().width - el.parentElement!.clientWidth);
    expect(overflow).toBeLessThanOrEqual(1);
    // Linux draws the same text some 24px wider across these columns, so fitting exactly here is not enough.
    const spare = await table.evaluate((el: HTMLElement) => {
      el.style.width = 'min-content';
      const needed = el.getBoundingClientRect().width;
      el.style.width = '';
      return el.parentElement!.clientWidth - needed;
    });
    expect(spare).toBeGreaterThanOrEqual(32);
  });

  for (const viewMode of ['focus', 'tiles'] as const) {
    test(`every control of every strategy tab is reachable: ${viewMode} view`, async ({ page }) => {
      await start(page, viewMode, 'expanded');
      await page.getByTestId('tab-strategy').click();
      for (const tab of ['strategy-tab-code', 'strategy-backtest-setup', 'strategy-tab-runs', 'strategy-tab-versions']) {
        await page.getByTestId(tab).click();
        if (tab === 'strategy-backtest-setup') await page.getByTestId('backtest-run').click();
        await page.waitForLoadState('networkidle');
        await expect.poll(() => cutOffControls(page), { message: tab, timeout: 3000 }).toEqual([]);
      }
    });
  }

  for (const section of ['accounts', 'data', 'ai', 'trading', 'general']) {
    test(`settings, ${section}: every control is reachable`, async ({ page }) => {
      await start(page, 'focus', 'expanded');
      await page.getByTestId('open-settings').click();
      await page.getByTestId(`settings-tab-${section}`).click();
      await page.waitForLoadState('networkidle');
      await expect.poll(() => cutOffControls(page), { timeout: 3000 }).toEqual([]);
      await expect(page.getByTestId('save-app-settings')).toBeInViewport({ ratio: 1 });
    });
  }
});

test.describe('At a roomy window', () => {
  test.use({ viewport: { width: 1920, height: 1080 } });

  test('the default tiles keep the wide chart', async ({ page }) => {
    await start(page, 'tiles', 'collapsed');
    const chart = (await page.locator('.react-grid-item').filter({ has: page.getByTestId('candle-chart') }).boundingBox())!;
    const watchlist = (await page.locator('.react-grid-item').filter({ has: page.getByTestId('watchlist-panel') }).boundingBox())!;
    expect(chart.width / watchlist.width).toBeGreaterThan(3);
  });
});
