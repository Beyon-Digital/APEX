import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';

/**
 * Automated checks against WCAG 2.1 A and AA. A serious or critical violation fails the run.
 * axe covers only part of the standard: keyboard paths and focus are tested where they live.
 */
const SECTIONS = [
  'chart', 'blotter', 'book',
  'market', 'scanner', 'news', 'analytics', 'graph', 'notebook', 'data',
  'strategy', 'ml',
  'running', 'automations',
  'activity', 'health',
];

const SETTINGS = ['accounts', 'data', 'ai', 'trading', 'general'];

async function violations(page: Page): Promise<string[]> {
  const result = await new AxeBuilder({ page })
    .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
    // The code editor is Monaco's own widget, with its own screen reader mode.
    .exclude('.monaco-editor')
    // The ticker repeats quotes that are all in the watchlist and market sections, and never rests.
    .exclude('[data-testid="ticker-tape"]')
    .analyze();
  return result.violations
    .filter((violation) => violation.impact === 'serious' || violation.impact === 'critical')
    .flatMap((violation) => violation.nodes.map((node) => {
      const data = node.any[0]?.data as { fgColor?: string; bgColor?: string; contrastRatio?: number } | undefined;
      const colours = data?.fgColor ? ` ${data.fgColor} on ${data.bgColor} = ${data.contrastRatio}` : '';
      return `${violation.id}${colours} | ${node.target.join(' ')} | ${node.html.slice(0, 140)}`;
    }));
}

/** Scans what is on screen and files anything found under `name`. */
async function check(page: Page, name: string, found: Record<string, string[]>) {
  await page.waitForLoadState('networkidle');
  // Entrance transitions are done by now; scanning mid-fade reads colours that never rest.
  await page.waitForTimeout(250);
  const list = await violations(page);
  if (list.length) found[name] = list;
}

async function start(page: Page, colorScheme: 'light' | 'dark', viewMode: 'focus' | 'tiles' = 'focus') {
  await page.emulateMedia({ colorScheme, reducedMotion: 'reduce' });
  await page.addInitScript((mode) => {
    if (sessionStorage.getItem('seeded')) return;
    localStorage.setItem('workspace-storage', JSON.stringify({ state: { viewMode: mode }, version: 0 }));
    sessionStorage.setItem('seeded', '1');
  }, viewMode);
  await page.goto('/');
  await page.waitForLoadState('networkidle');
}

async function palette(page: Page, query: string) {
  await page.keyboard.press('Control+k');
  await page.getByTestId('palette-input').fill(query);
}

test.use({ viewport: { width: 1280, height: 800 } });

for (const scheme of ['light', 'dark'] as const) {
  test.describe(`Accessibility, ${scheme}`, () => {
    test('every section', async ({ page }) => {
      test.slow();
      await start(page, scheme);
      const found: Record<string, string[]> = {};
      for (const section of SECTIONS) {
        await page.getByTestId(`tab-${section}`).click();
        await check(page, section, found);
      }
      expect(found).toEqual({});
    });

    test('tiled workspace and Copilot', async ({ page }) => {
      await start(page, scheme, 'tiles');
      const found: Record<string, string[]> = {};
      await check(page, 'tiles', found);
      await page.getByTestId('copilot-launch').click();
      await check(page, 'tiles with Copilot', found);
      expect(found).toEqual({});
    });

    test('settings', async ({ page }) => {
      await start(page, scheme);
      await page.getByTestId('open-settings').click();
      const found: Record<string, string[]> = {};
      for (const section of SETTINGS) {
        await page.getByTestId(`settings-tab-${section}`).click();
        await check(page, section, found);
      }
      expect(found).toEqual({});
    });

    test('views inside the sections', async ({ page }) => {
      test.slow();
      await start(page, scheme);
      const found: Record<string, string[]> = {};
      for (const [section, prefix] of [['ml', 'ml-tab-'], ['activity', 'activity-view-']]) {
        await page.getByTestId(`tab-${section}`).click();
        const views = page.locator(`[data-testid^="${prefix}"]`);
        await expect(views.first()).toBeVisible();
        for (const id of await views.evaluateAll((all) => all.map((el) => (el as HTMLElement).dataset.testid!))) {
          await page.getByTestId(id).click();
          await check(page, id, found);
        }
      }

      await page.getByTestId('tab-chart').click();
      await page.getByTestId('chart-indicators-btn').click();
      await check(page, 'indicator menu', found);
      await page.getByTestId('chart-indicators-btn').click();

      await page.getByTestId('watchlist-add-button').click();
      await check(page, 'add to watchlist', found);
      await page.keyboard.press('Escape');

      await page.locator('[data-testid^="feed-badge-"]').first().click();
      await expect(page.getByTestId('feed-menu')).toBeVisible();
      await check(page, 'feed menu', found);
      await page.keyboard.press('Escape');

      await page.getByTestId('create-alert-button').click();
      await check(page, 'new alert', found);
      await page.keyboard.press('Escape');
      await page.getByTestId('alerts-tab-history').click();
      await check(page, 'alert history', found);

      await page.getByTestId('order-type-select').selectOption('STOP_LIMIT');
      await page.getByTestId('order-quantity-input').fill('1');
      await check(page, 'stop limit ticket', found);

      expect(found).toEqual({});
    });

    test('first-run checklist, a halt and the integrity problems', async ({ page }) => {
      await page.addInitScript(() => { (window as unknown as { __mockVaultStart: string }).__mockVaultStart = 'uninitialized'; });
      await start(page, scheme);
      const found: Record<string, string[]> = {};
      await expect(page.getByTestId('vault-gate')).toBeVisible();
      await check(page, 'vault question', found);
      await page.getByTestId('vault-skip').click();
      await expect(page.getByTestId('setup-checklist')).toBeVisible();
      await check(page, 'setup checklist', found);
      await page.getByTestId('setup-collapse').click();
      await check(page, 'setup checklist the other way', found);

      await page.evaluate(async () => {
        const path = '/src/lib/tauri.ts';
        const api = await import(/* @vite-ignore */ path);
        await api.placeOrder({ symbol: 'RELIANCE.NS', side: 'BUY', order_type: 'Market', quantity: 1, price: null, stop_price: null, broker_id: 'paper', tag: null }, null);
        await api.killSwitch();
        const hooks = (window as unknown as { __apexMock: { ledger: { tamperEvent: (s: string, n: number) => void }; recordActivity: (...a: unknown[]) => void } }).__apexMock;
        hooks.ledger.tamperEvent('orders', 1);
        hooks.recordActivity('external', 'settings.external_edit', 'system', 'config/apex.toml', 'Settings file changed outside APEX', false, 'detail');
      });
      await page.getByTestId('tab-health').click();
      await expect(page.getByTestId('health-reset-halt')).toBeEnabled({ timeout: 10000 });
      await check(page, 'halted', found);
      await page.getByTestId('health-reset-halt').click();
      await check(page, 'reset question', found);
      await page.keyboard.press('Escape');

      await page.getByTestId('tab-activity').click();
      await page.locator('[data-testid="activity-row"][data-ok="false"] [data-testid="activity-row-toggle"]').first().click();
      await check(page, 'failed entry open', found);
      await page.getByTestId('activity-view-orders').click();
      await check(page, 'order timelines', found);
      await page.getByTestId('activity-view-integrity').click();
      await page.getByTestId('ledger-verify').click();
      await expect(page.getByTestId('ledger-problem').first()).toBeVisible();
      await check(page, 'integrity problems', found);
      expect(found).toEqual({});
    });

    test('overlays', async ({ page }) => {
      await start(page, scheme);
      const found: Record<string, string[]> = {};

      await page.keyboard.press('Control+k');
      await expect(page.getByTestId('command-palette')).toBeVisible();
      await check(page, 'command palette', found);
      await page.keyboard.press('Escape');

      await palette(page, 'stop everything');
      await page.keyboard.press('Enter');
      await expect(page.getByRole('alertdialog')).toBeVisible();
      await check(page, 'confirm stop', found);
      await page.keyboard.press('Escape');

      await palette(page, 'arm live');
      await page.keyboard.press('Enter');
      await expect(page.getByRole('alertdialog')).toBeVisible();
      await check(page, 'arm live', found);
      await page.keyboard.press('Escape');

      await page.getByRole('button', { name: 'Notifications' }).click();
      await check(page, 'notifications', found);
      await page.keyboard.press('Escape');

      await page.getByTestId('workspace-save-layout').click();
      await check(page, 'save layout', found);
      await page.getByRole('button', { name: 'Cancel' }).click();

      await page.getByTestId('workspace-load-layout').click();
      await check(page, 'load layout', found);
      await page.getByRole('button', { name: 'Cancel' }).click();

      await page.locator('body').click({ position: { x: 5, y: 5 } });
      await page.keyboard.press('?');
      await check(page, 'keyboard help', found);

      expect(found).toEqual({});
    });
  });
}
