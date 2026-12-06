import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';
import { COINBASE, DEMO, install, openPlugins, pack, publisher } from './pluginPackages';

/**
 * Data plugins on the Connections screen: one list of sources, one choice per symbol. A plugin is
 * marked as one, prices only the symbols it was chosen for, and can never take an order.
 */

const ID = 'apex-examples.coinbase-md';
const FEED = `plugin:${ID}`;
const NAME = 'Coinbase public prices (example) (plugin)';

const source = (page: Page, symbol: string) => page.getByTestId(`symbol-source-${symbol}`);
const active = (page: Page, symbol: string) => page.getByTestId(`symbol-active-${symbol}`);
const mark = (page: Page, symbol: string) => page.getByTestId(`plugin-mark-${symbol}`);
const doing = (page: Page) => page.getByTestId(`plugin-doing-${ID}`);
const listed = (page: Page) => page.getByTestId(`data-feed-${FEED}`);
const prefs = (page: Page) => page.evaluate(() => JSON.parse(localStorage.getItem('market-storage') ?? '{"state":{"providerPrefs":{}}}').state.providerPrefs);
const symbols = (page: Page) => page.locator('[data-testid^="symbol-source-"]').evaluateAll((all) => all.map((el) => el.getAttribute('data-testid')!.slice('symbol-source-'.length)));

async function installCoinbase(page: Page) {
  await openPlugins(page);
  await install(page, pack(COINBASE(), publisher()));
  await expect(listed(page)).toBeVisible();
}

test.use({ viewport: { width: 1280, height: 800 } });

test.beforeEach(async ({ page }) => {
  await page.goto('/');
  await page.waitForLoadState('networkidle');
});

test.describe('Data plugins on the Connections screen', () => {
  test('are managed under Live data, among the sources; Settings links there', async ({ page }) => {
    await page.getByTestId('open-settings').click();
    await page.getByTestId('settings-tab-data').click();
    await expect(page.getByTestId('market-data-settings-section')).toBeVisible();
    await expect(page.getByTestId('plugins-section')).toHaveCount(0);
    await page.getByTestId('settings-open-plugins').click();
    await expect(page.getByTestId('connections-tab-data')).toHaveAttribute('data-state', 'active');
    await expect(page.getByRole('region', { name: 'Sources' }).getByTestId('plugins-section')).toBeVisible();
    await expect(page.getByRole('heading', { name: 'Data plugins' })).toBeFocused();
    await expect(page.getByRole('heading', { name: 'Data plugins' })).toBeInViewport();

    // Opening the screen any other way starts at its top.
    await page.getByRole('button', { name: 'Close connections' }).click();
    await page.getByTestId('open-connections').click();
    await expect(page.getByRole('heading', { level: 1, name: 'Connections' })).toBeFocused();
  });

  test('a link to them lands on them even while the sources above are still being read', async ({ page }) => {
    await page.setViewportSize({ width: 1024, height: 700 });
    await page.evaluate(() => { (window as unknown as { __mockFaults: object }).__mockFaults = { get_symbol_feeds: { delayMs: 700 } }; });
    await page.getByTestId('open-settings').click();
    await page.getByTestId('settings-tab-data').click();
    await page.getByTestId('settings-open-plugins').click();
    await expect(page.getByTestId('symbol-source-TCS.NS')).toBeVisible();
    const below = () => page.getByRole('heading', { name: 'Data plugins' }).evaluate((el) => el.getBoundingClientRect().top - el.closest('[data-testid="connections-scroll"]')!.getBoundingClientRect().top);
    await expect.poll(below).toBeLessThan(60);
  });

  test('are found from the command palette', async ({ page }) => {
    await page.keyboard.press('Control+k');
    await page.getByTestId('palette-input').fill('install plugin');
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('connections-tab-data')).toHaveAttribute('data-state', 'active');
    await expect(page.getByTestId('plugins-section')).toBeVisible();
  });

  test('one is installed, listed once as a plugin, chosen for one symbol, and removed', async ({ page }) => {
    await installCoinbase(page);

    // Once among the sources, marked, and covering nothing until chosen.
    const row = page.getByTestId(`plugin-${ID}`);
    await expect(listed(page)).toHaveCount(1);
    await expect(row.getByTestId(`data-feed-${FEED}`)).toHaveCount(1);
    await expect(page.getByRole('region', { name: 'Sources' }).getByText(NAME, { exact: true })).toHaveCount(1);
    await expect(page.getByRole('region', { name: 'Sources' }).getByRole('heading', { name: /Coinbase public prices/ })).toHaveText(NAME);
    await expect(listed(page)).toContainText('Quality: plugin');
    await expect(doing(page)).toHaveText('No ticker uses it yet.');
    await expect(row).not.toContainText(/Serves \d|Can serve|Built in/);
    await expect(page.getByTestId(`adapter-card-${FEED}`)).toHaveCount(0);

    const watched = await symbols(page);
    expect(watched.length).toBeGreaterThan(1);
    for (const symbol of watched) {
      await expect(source(page, symbol)).toHaveValue('auto');
      await expect(source(page, symbol).locator(`option[value="${FEED}"]`)).toHaveText(NAME);
      await expect(mark(page, symbol)).toHaveCount(0);
      await expect(active(page, symbol)).toHaveText('Yahoo Finance');
    }
    await expect(page.getByTestId('bulk-source').locator(`option[value="${FEED}"]`)).toHaveText(NAME);

    // Chosen for one symbol, and for no other.
    await source(page, 'TCS.NS').selectOption(FEED);
    await expect(active(page, 'TCS.NS')).toHaveText(NAME);
    await expect(mark(page, 'TCS.NS')).toHaveText('Plugin');
    await expect(doing(page)).toHaveText('Prices TCS.NS.');
    await expect(mark(page, 'AAPL')).toHaveCount(0);
    await expect(source(page, 'AAPL')).toHaveValue('auto');
    await expect(active(page, 'AAPL')).toHaveText('Yahoo Finance');
    const answer = page.getByTestId('connections-answer-data');
    await expect(answer).toContainText(NAME);
    await expect(answer).not.toContainText('(plugin) (plugin)');
    expect(await prefs(page)).toEqual({ 'TCS.NS': FEED });

    // Removing it returns the symbol to automatic.
    await page.getByTestId(`plugin-details-${ID}`).click();
    await page.getByTestId(`plugin-remove-${ID}`).click();
    await page.getByTestId('plugin-remove-confirm').click();
    await expect(listed(page)).toHaveCount(0);
    await expect(source(page, 'TCS.NS')).toHaveValue('auto');
    await expect(source(page, 'TCS.NS').locator(`option[value="${FEED}"]`)).toHaveCount(0);
    await expect(page.getByTestId('bulk-source').locator(`option[value="${FEED}"]`)).toHaveCount(0);
    await expect(active(page, 'TCS.NS')).toHaveText('Yahoo Finance');
    await expect(mark(page, 'TCS.NS')).toHaveCount(0);
    expect(await prefs(page)).toEqual({});
    await page.getByRole('button', { name: 'Close connections' }).click();
    await expect(page.getByTestId('feed-badge-TCS.NS')).toHaveAttribute('title', /automatic/);
  });

  test('a choice made on the watchlist shows here, and automatic releases it', async ({ page }) => {
    await installCoinbase(page);
    await page.getByRole('button', { name: 'Close connections' }).click();
    await page.getByTestId('feed-badge-AAPL').click();
    await expect(page.getByTestId(`feed-option-${FEED}`)).toHaveCount(1);
    await page.getByTestId(`feed-option-${FEED}`).click();
    await expect(page.getByTestId('feed-badge-AAPL')).toHaveText('PL');

    await openPlugins(page);
    await expect(source(page, 'AAPL')).toHaveValue(FEED);
    await expect(doing(page)).toHaveText('Prices AAPL.');
    await source(page, 'AAPL').selectOption('auto');
    await expect(doing(page)).toHaveText('No ticker uses it yet.');
    await expect(mark(page, 'AAPL')).toHaveCount(0);
    expect(await prefs(page)).toEqual({});
  });

  test('a disabled one keeps the choice, says so, and prices nothing', async ({ page }) => {
    await installCoinbase(page);
    await source(page, 'TCS.NS').selectOption(FEED);
    await expect(active(page, 'TCS.NS')).toHaveText(NAME);
    await page.getByTestId(`plugin-toggle-${ID}`).click();
    await expect(page.getByTestId(`plugin-state-${ID}`)).toHaveText('Disabled');
    await expect(source(page, 'TCS.NS')).toHaveValue(FEED);
    await expect(source(page, 'TCS.NS').locator('option:checked')).toHaveText('Coinbase public prices (example) (plugin, disabled)');
    // The closed list cuts the name short, so the mark under it says it too.
    await expect(mark(page, 'TCS.NS')).toHaveText('Plugin, disabled');
    await expect(active(page, 'TCS.NS')).toHaveText('Yahoo Finance');
    // It is offered to no other symbol while disabled.
    await expect(source(page, 'AAPL').locator(`option[value="${FEED}"]`)).toHaveCount(0);
    await expect(listed(page)).toHaveCount(1);

    await page.getByTestId(`plugin-toggle-${ID}`).click();
    await expect(active(page, 'TCS.NS')).toHaveText(NAME);
    await expect(mark(page, 'TCS.NS')).toHaveText('Plugin');
  });

  test('a stopped one keeps the choice, says it is not sending, and another source serves', async ({ page }) => {
    await installCoinbase(page);
    await source(page, 'TCS.NS').selectOption(FEED);
    await expect(active(page, 'TCS.NS')).toHaveText(NAME);
    await page.evaluate((id) => {
      (window as unknown as { __apexMock: { patchMockPlugin: (...a: unknown[]) => void } }).__apexMock.patchMockPlugin(id, { state: 'faulted', message: 'the call used up its fuel' });
    }, ID);
    await expect(mark(page, 'TCS.NS')).toHaveText('Plugin, not sending', { timeout: 8000 });
    await expect(active(page, 'TCS.NS')).toHaveText('Yahoo Finance');
    await expect(source(page, 'AAPL').locator(`option[value="${FEED}"]`)).toBeDisabled();
  });

  test('none can be picked for orders', async ({ page }) => {
    await installCoinbase(page);
    await source(page, 'TCS.NS').selectOption(FEED);
    await page.getByTestId('connections-tab-orders').click();
    const choice = page.getByTestId('active-broker-select');
    expect(await choice.locator('option').evaluateAll((all) => all.map((o) => (o as HTMLOptionElement).value))).toEqual(['paper', 'zerodha']);
    await expect(page.getByTestId(`orders-blocked-${FEED}`)).toHaveCount(0);
    await expect(page.getByTestId('connections-page').getByText('Data plugins cannot take orders either.')).toHaveCount(1);
    await expect(page.getByTestId('plugins-section')).toHaveCount(0);
    await page.getByRole('button', { name: 'Close connections' }).click();
    const ticket = page.getByTestId('order-broker-select').locator('option');
    expect(await ticket.evaluateAll((all) => all.filter((o) => (o as HTMLOptionElement).value.startsWith('plugin:')).length)).toBe(0);
    await expect(ticket.filter({ hasText: 'Coinbase public' })).toHaveCount(0);
  });

  test('locking the vault from the bar above is said on the plugins at once', async ({ page }) => {
    await openPlugins(page);
    await page.getByTestId('plugin-file').setInputFiles({ name: 'demo.apexplug', mimeType: 'application/octet-stream', buffer: pack(DEMO(), publisher()) });
    await page.getByTestId('plugin-grant-demo').check();
    await page.getByTestId('plugin-trust').check();
    await page.getByTestId('plugin-install-confirm').click();
    await expect(page.getByTestId('plugin-install')).toHaveCount(0);
    await expect(page.getByTestId('plugins-vault')).toHaveCount(0);
    await page.getByTestId('vault-lock').click();
    await page.getByTestId('vault-skip').click();
    await expect(page.getByTestId('plugins-vault')).toContainText('locked', { timeout: 2000 });
  });
});

/** Linux draws text wider than macOS: with its long names wrapped, the table must still keep a margin. */
const tableRoom = (page: Page) => page.getByTestId('symbol-table').evaluate((table) => {
  const probe = table.cloneNode(true) as HTMLTableElement;
  probe.style.width = 'min-content';
  probe.style.position = 'absolute';
  probe.style.visibility = 'hidden';
  table.parentElement!.append(probe);
  const needed = probe.getBoundingClientRect().width;
  probe.remove();
  return table.parentElement!.clientWidth - needed;
});

for (const sidebar of ['collapsed', 'expanded'] as const) {
  test.describe(`Plugins in the smallest window, sidebar ${sidebar}`, () => {
    test.use({ viewport: { width: 1024, height: 700 } });

    test('fit without sideways scrolling, with room to spare', async ({ page }) => {
      await page.addInitScript((side) => localStorage.setItem('apex.sidebar.collapsed', String(side === 'collapsed')), sidebar);
      await page.reload();
      await page.waitForLoadState('networkidle');
      await installCoinbase(page);
      await source(page, 'TCS.NS').selectOption(FEED);
      await page.getByTestId(`plugin-details-${ID}`).click();
      await expect(active(page, 'TCS.NS')).toHaveText(NAME);
      const overflow = await page.getByTestId('connections-scroll').evaluate((el) => el.scrollWidth - el.clientWidth);
      expect(overflow).toBeLessThanOrEqual(0);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
      const scroller = await page.getByTestId('symbol-table').evaluate((el) => el.parentElement!.scrollWidth - el.parentElement!.clientWidth);
      expect(scroller).toBeLessThanOrEqual(0);
      expect(await tableRoom(page)).toBeGreaterThanOrEqual(30);
      // The tab says how many symbols are served, whole: a plugin's long name must not cut it off.
      const answer = page.getByTestId('connections-answer-data');
      await expect(answer).toContainText('7 of 7 symbols');
      expect(await answer.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
    });
  });
}

for (const scheme of ['light', 'dark'] as const) {
  test(`plugins among the sources have no serious accessibility violations, ${scheme}`, async ({ page }) => {
    test.slow();
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    await page.reload();
    await page.waitForLoadState('networkidle');
    const found: string[] = [];
    const scan = async (name: string) => {
      await page.waitForTimeout(250);
      const result = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa']).exclude('[data-testid="ticker-tape"]').analyze();
      result.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical')
        .forEach((v) => v.nodes.forEach((n) => found.push(`${name}: ${v.id} | ${n.target.join(' ')} | ${n.html.slice(0, 120)}`)));
    };
    await installCoinbase(page);
    await source(page, 'TCS.NS').selectOption(FEED);
    await expect(mark(page, 'TCS.NS')).toBeVisible();
    await scan('chosen');
    await page.getByTestId(`plugin-toggle-${ID}`).click();
    await expect(page.getByTestId(`plugin-state-${ID}`)).toHaveText('Disabled');
    await scan('disabled');
    await page.getByTestId('connections-tab-orders').click();
    await scan('orders');
    expect(found).toEqual([]);
  });
}
