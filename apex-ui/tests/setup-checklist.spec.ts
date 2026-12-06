import { expect, test, type Page } from '@playwright/test';

/**
 * The first-run checklist: create the vault, stay on paper or connect a broker, add symbols, open
 * Trade. Each step reflects what the app reports, it can be hidden and reopened, it never covers or
 * blocks the app, and nothing in it arms live trading or sends an order.
 */

const checklist = (page: Page) => page.getByTestId('setup-checklist');
const step = (page: Page, id: 'vault' | 'broker' | 'symbols' | 'trade') => page.getByTestId(`setup-step-${id}`);

const api = <T = unknown>(page: Page, fn: string, ...args: unknown[]) =>
  page.evaluate(async ([name, a]) => {
    const path = '/src/lib/tauri.ts';
    const mod = await import(/* @vite-ignore */ path) as Record<string, (...x: unknown[]) => Promise<unknown>>;
    return mod[name as string](...(a as unknown[]));
  }, [fn, args] as const) as Promise<T>;

const calls = (page: Page) => page.evaluate(() => (window as unknown as { __ipcLog: { cmd: string }[] }).__ipcLog.map((c) => c.cmd));

/** Anything that arms live trading, switches something on or sends an order. */
const ACTING = ['set_live_armed', 'preview_order', 'place_order', 'preview_close_position', 'close_position', 'run_strategy_file', 'preview_enable_automation', 'set_automation_enabled', 'modify_order', 'cancel_order'];

interface Options { vault?: 'uninitialized' | 'locked' | 'unlocked'; symbols?: string[]; viewMode?: 'focus' | 'tiles' }

/** Start as a first run: no vault yet unless said otherwise. */
async function start(page: Page, { vault = 'uninitialized', symbols, viewMode }: Options = {}) {
  await page.addInitScript(([status, list, mode]) => {
    const w = window as unknown as { __mockVaultStart: unknown; __ipcLog: unknown[] };
    w.__mockVaultStart = status;
    w.__ipcLog = [];
    if (sessionStorage.getItem('seeded')) return;
    if (mode) localStorage.setItem('workspace-storage', JSON.stringify({ state: { viewMode: mode }, version: 0 }));
    if (list) localStorage.setItem('market-storage', JSON.stringify({ state: { lists: [{ id: 'default', name: 'Watchlist', symbols: list }], activeListId: 'default', watchlist: list }, version: 0 }));
    sessionStorage.setItem('seeded', '1');
  }, [vault, symbols ?? null, viewMode ?? null] as const);
  await page.goto('/');
  await page.waitForLoadState('networkidle');
}

/** A first run, past the vault question. */
async function firstRun(page: Page, options: Options = {}) {
  await start(page, options);
  if ((options.vault ?? 'uninitialized') !== 'unlocked') await page.getByTestId('vault-skip').click();
  await expect(checklist(page)).toBeVisible();
}

test.describe('First-run checklist', () => {
  // Tall enough for it to open with its steps; the short window has its own tests.
  test.use({ viewport: { width: 1280, height: 860 } });

  test('is not shown where a vault already exists', async ({ page }) => {
    await start(page, { vault: 'unlocked' });
    await expect(page.getByTestId('status-strip')).toBeVisible();
    await expect(checklist(page)).toHaveCount(0);
  });

  test('shows on a first run, with each step as things stand', async ({ page }) => {
    await firstRun(page);
    await expect(step(page, 'vault')).toHaveAttribute('data-state', 'todo');
    await expect(step(page, 'broker')).toHaveAttribute('data-state', 'todo');
    await expect(step(page, 'broker')).toContainText('Orders go to Paper Trading');
    await expect(step(page, 'symbols')).toHaveAttribute('data-state', 'done');
    await expect(step(page, 'symbols')).toContainText('7 symbols');
    await expect(step(page, 'trade')).toHaveAttribute('data-state', 'todo');
    await expect(page.getByTestId('setup-progress')).toHaveText('1 of 4 done');
  });

  test('never blocks the app', async ({ page }) => {
    await firstRun(page);
    await page.getByTestId('tab-running').click();
    await expect(page.getByTestId('run-panel')).toBeVisible();
    await expect(checklist(page)).toBeVisible();
    await page.getByTestId('open-settings').click();
    await expect(page.getByTestId('settings-panel')).toBeVisible();
    await expect(checklist(page)).toBeVisible();
    await expect(page.getByRole('dialog')).toHaveCount(0);
  });

  test('creates the vault from its step; Escape on the question changes nothing', async ({ page }) => {
    await firstRun(page);
    await page.getByTestId('setup-vault-action').click();
    await expect(page.getByTestId('vault-gate')).toBeVisible();
    await expect(page.getByTestId('vault-passphrase-input')).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('vault-gate')).toHaveCount(0);
    await expect(page.getByTestId('setup-vault-action')).toBeFocused();
    await expect(step(page, 'vault')).toHaveAttribute('data-state', 'todo');
    await page.keyboard.press('Enter');
    await page.getByTestId('vault-passphrase-input').fill('a long test phrase');
    await page.getByTestId('vault-confirm-input').fill('a long test phrase');
    await page.getByTestId('vault-submit').click();
    await expect(page.getByTestId('vault-gate')).toHaveCount(0);
    await expect(step(page, 'vault')).toHaveAttribute('data-state', 'done');
    await expect(step(page, 'vault')).toContainText('unlocked');
    await expect(page.getByRole('heading', { name: 'Set up APEX' })).toBeFocused();
  });

  test('a locked vault counts as created and offers to unlock it', async ({ page }) => {
    await firstRun(page);
    await api(page, 'vaultInit', 'a long test phrase');
    await api(page, 'vaultLock');
    await expect(step(page, 'vault')).toHaveAttribute('data-state', 'done', { timeout: 10000 });
    await expect(step(page, 'vault')).toContainText('locked');
    await page.getByTestId('setup-vault-action').click();
    await expect(page.getByTestId('vault-gate')).toContainText('Unlock');
  });

  test('a vault that cannot be read is not known, and can be read again', async ({ page }) => {
    await start(page, { vault: 'unlocked' });
    await page.evaluate(() => { (window as unknown as { __mockFaults: unknown }).__mockFaults = { vault_status: { error: 'no vault file access' } }; });
    await page.keyboard.press('Control+k');
    await page.getByTestId('palette-input').fill('setup checklist');
    await page.keyboard.press('Enter');
    await expect(step(page, 'vault')).toHaveAttribute('data-state', 'unknown');
    await expect(step(page, 'vault')).toContainText('no vault file access');
    await page.evaluate(() => { (window as unknown as { __mockFaults: unknown }).__mockFaults = {}; });
    await page.getByTestId('setup-vault-retry').click();
    await expect(step(page, 'vault')).toHaveAttribute('data-state', 'done');
  });

  test('staying on paper is a choice that is remembered', async ({ page }) => {
    await firstRun(page);
    await page.getByTestId('setup-broker-paper').click();
    await expect(step(page, 'broker')).toHaveAttribute('data-state', 'done');
    await expect(step(page, 'broker')).toContainText('Staying on paper');
    await page.reload();
    await page.getByTestId('vault-skip').click();
    await expect(step(page, 'broker')).toHaveAttribute('data-state', 'done');
  });

  test('connecting a broker goes to the order connections, and a session shows the step done without arming', async ({ page }) => {
    await firstRun(page);
    await page.getByTestId('setup-broker-connect').click();
    await expect(page.getByTestId('connections-tab-orders')).toHaveAttribute('data-state', 'active');
    await api(page, 'setBrokerSession', 'zerodha', 'mock-session');
    await expect(step(page, 'broker')).toHaveAttribute('data-state', 'done', { timeout: 10000 });
    await expect(step(page, 'broker')).toContainText('Zerodha Kite is connected');
    await expect(step(page, 'broker')).toContainText('Orders go to Paper Trading');
    await expect(page.getByTestId('live-arm-toggle')).toHaveText('Live off');
    expect((await calls(page)).filter((c) => ACTING.includes(c))).toEqual([]);
  });

  test('connections that cannot be read leave the broker step unknown', async ({ page }) => {
    await firstRun(page);
    await page.evaluate(() => { (window as unknown as { __mockFaults: unknown }).__mockFaults = { list_broker_connections: { error: 'broker list unavailable' } }; });
    await expect(step(page, 'broker')).toHaveAttribute('data-state', 'unknown', { timeout: 10000 });
    await expect(step(page, 'broker')).toContainText('broker list unavailable');
  });

  test('adding symbols opens the add field in the watchlist', async ({ page }) => {
    await firstRun(page, { symbols: [] });
    await expect(step(page, 'symbols')).toHaveAttribute('data-state', 'todo');
    await page.getByTestId('tab-strategy').click();
    await page.getByTestId('setup-symbols-action').click();
    const field = page.getByTestId('watchlist-symbol-input');
    await expect(field).toBeFocused();
    await field.fill('AAPL');
    await page.keyboard.press('Enter');
    await expect(step(page, 'symbols')).toHaveAttribute('data-state', 'done');
    await expect(step(page, 'symbols')).toContainText('1 symbol on');
  });

  test('adding symbols works in tiles too', async ({ page }) => {
    await firstRun(page, { symbols: [], viewMode: 'tiles' });
    await page.getByTestId('setup-symbols-action').click();
    await expect(page.getByTestId('watchlist-symbol-input')).toBeFocused();
  });

  test('opening Trade ticks the last step and sends nothing', async ({ page }) => {
    await firstRun(page);
    await page.getByTestId('tab-news').click();
    await page.getByTestId('setup-trade-action').click();
    await expect(page.getByTestId('order-entry-panel')).toBeVisible();
    await expect(step(page, 'trade')).toHaveAttribute('data-state', 'done');
    expect((await calls(page)).filter((c) => ACTING.includes(c))).toEqual([]);
  });

  test('says when every step is done', async ({ page }) => {
    await firstRun(page);
    await api(page, 'vaultInit', 'a long test phrase');
    await page.getByTestId('setup-broker-paper').click();
    await page.getByTestId('setup-trade-action').click();
    await expect(page.getByTestId('setup-progress')).toHaveText('All 4 done', { timeout: 10000 });
  });

  test('folds to one line and stays folded', async ({ page }) => {
    await firstRun(page);
    const toggle = page.getByTestId('setup-collapse');
    await expect(toggle).toHaveAttribute('aria-expanded', 'true');
    await toggle.click();
    await expect(step(page, 'vault')).toBeHidden();
    await expect(page.getByTestId('setup-progress')).toBeVisible();
    expect((await checklist(page).boundingBox())!.height).toBeLessThanOrEqual(56);
    await page.reload();
    await page.getByTestId('vault-skip').click();
    await expect(toggle).toHaveAttribute('aria-expanded', 'false');
  });

  test('folded, it names the next step and offers it', async ({ page }) => {
    await firstRun(page);
    await page.getByTestId('setup-collapse').click();
    await expect(page.getByTestId('setup-next')).toHaveText('Next: Create a vault');
    await page.getByTestId('setup-vault-action').click();
    await expect(page.getByTestId('vault-gate')).toBeVisible();
  });

  test('hidden stays hidden, and reopens from settings and the command palette', async ({ page }) => {
    await firstRun(page);
    await page.getByTestId('setup-dismiss').focus();
    await page.keyboard.press('Enter');
    await expect(checklist(page)).toHaveCount(0);
    // Focus goes to where it can be brought back from.
    await expect(page.getByTestId('open-settings')).toBeFocused();
    await page.reload();
    await page.getByTestId('vault-skip').click();
    await expect(page.getByTestId('status-strip')).toBeVisible();
    await expect(checklist(page)).toHaveCount(0);

    await page.getByTestId('open-settings').click();
    await page.getByTestId('settings-tab-general').click();
    await page.getByTestId('settings-show-setup').click();
    await expect(checklist(page)).toBeVisible();
    await expect(page.getByRole('heading', { name: 'Set up APEX' })).toBeFocused();
    await page.getByTestId('setup-dismiss').click();

    await page.keyboard.press('Control+k');
    await page.getByTestId('palette-input').fill('setup checklist');
    await page.keyboard.press('Enter');
    await expect(checklist(page)).toBeVisible();
    await expect(page.getByRole('heading', { name: 'Set up APEX' })).toBeFocused();
  });

  test.describe('in the smallest window', () => {
    test.use({ viewport: { width: 1024, height: 700 } });

    test('starts as one line, with room to spare, and leaves the order ticket usable', async ({ page }) => {
      // The sidebar open: the narrowest the workspace gets.
      await page.addInitScript(() => localStorage.setItem('apex.sidebar.collapsed', 'false'));
      await firstRun(page);
      await expect(page.getByTestId('setup-collapse')).toHaveAttribute('aria-expanded', 'false');
      expect((await checklist(page).boundingBox())!.height).toBeLessThanOrEqual(56);
      // Linux draws text wider: the line must not be a tight fit.
      const spare = await page.getByTestId('setup-next').evaluate((el) => {
        const box = el.parentElement!;
        const used = [...box.children].reduce((sum, child) => sum + child.getBoundingClientRect().width + 8, 8);
        return box.clientWidth - used;
      });
      expect(spare).toBeGreaterThanOrEqual(30);
      await expect(page.getByTestId('order-quantity-input')).toBeInViewport({ ratio: 1 });
      await expect(page.getByTestId('order-submit-button')).toBeInViewport({ ratio: 1 });
    });

    test('opened, every step and its actions are in view', async ({ page }) => {
      await firstRun(page);
      await page.getByTestId('setup-collapse').click();
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
      for (const id of ['setup-vault-action', 'setup-broker-paper', 'setup-broker-connect', 'setup-symbols-action', 'setup-trade-action', 'setup-collapse', 'setup-dismiss']) {
        await expect(page.getByTestId(id)).toBeInViewport({ ratio: 1 });
      }
      await page.getByTestId('order-submit-button').scrollIntoViewIfNeeded();
      await expect(page.getByTestId('order-submit-button')).toBeInViewport({ ratio: 1 });
      // Going to Trade from it folds it away again, so the ticket has its height back.
      await page.getByTestId('setup-trade-action').click();
      await expect(page.getByTestId('setup-collapse')).toHaveAttribute('aria-expanded', 'false');
      await expect(page.getByTestId('order-quantity-input')).toBeInViewport({ ratio: 1 });
    });
  });
});
