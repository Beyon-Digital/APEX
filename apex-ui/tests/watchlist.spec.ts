import { expect, test, type Page } from '@playwright/test';
import { calls, fault, faultAtStart, logCommands, open, violations } from './tradeHelpers';

const panel = (page: Page) => page.getByTestId('watchlist-panel');
const item = (page: Page, symbol: string) => page.getByTestId(`watchlist-item-${symbol}`);
const symbols = (page: Page) => panel(page).locator('[data-testid^="watchlist-item-"]')
  .evaluateAll((rows) => rows.map((row) => (row as HTMLElement).dataset.testid!.replace('watchlist-item-', '')));
const stored = (page: Page) => page.evaluate(() => JSON.parse(localStorage.getItem('market-storage') ?? '{}').state);
const DEFAULTS = ['RELIANCE.NS', 'TCS.NS', 'HDFCBANK.NS', 'INFY.NS', 'AAPL', 'MSFT', 'GOOGL'];

const remove = (page: Page, symbol: string) => item(page, symbol).getByTestId('watchlist-remove-button').click();

async function newList(page: Page, name: string) {
  await page.getByTestId('watchlist-list-menu').click();
  await page.getByTestId('watchlist-list-new').click();
  await page.getByTestId('watchlist-name-input').fill(name);
  await page.getByTestId('watchlist-name-input').press('Enter');
}

async function add(page: Page, symbol: string) {
  await page.getByTestId('watchlist-add-button').click();
  await page.getByTestId('watchlist-symbol-input').fill(symbol);
  await page.getByTestId('watchlist-confirm-add').click();
  await expect(item(page, symbol)).toBeVisible();
  await page.getByTestId('watchlist-symbol-input').press('Escape');
}

const choose = (page: Page, name: string) => page.getByTestId('watchlist-list-select').selectOption({ label: name });

test.describe('Removing from the watchlist', () => {
  test.beforeEach(async ({ page }) => { await logCommands(page); await open(page); });

  test('can be undone, and the symbol returns to its place', async ({ page }) => {
    await remove(page, 'TCS.NS');
    await expect(item(page, 'TCS.NS')).toHaveCount(0);
    const bar = page.getByTestId('watchlist-undo');
    await expect(bar).toContainText('Removed TCS.NS from Watchlist.');
    await expect(bar.getByRole('button', { name: 'Undo' })).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(bar).toHaveCount(0);
    expect(await symbols(page)).toEqual(DEFAULTS);
  });

  test('a pinned data feed comes back with it', async ({ page }) => {
    await page.getByTestId('feed-badge-TCS.NS').click();
    await page.getByTestId('feed-option-yahoo').click();
    await expect.poll(async () => (await stored(page)).providerPrefs).toEqual({ 'TCS.NS': 'yahoo' });
    await remove(page, 'TCS.NS');
    expect((await stored(page)).providerPrefs).toEqual({});
    await page.getByTestId('watchlist-undo').getByRole('button', { name: 'Undo' }).click();
    expect((await stored(page)).providerPrefs).toEqual({ 'TCS.NS': 'yahoo' });
  });

  test('Delete removes the focused row, and Ctrl+Z takes back one removal at a time', async ({ page }) => {
    await item(page, 'TCS.NS').focus();
    await page.keyboard.press('Delete');
    await item(page, 'AAPL').focus();
    await page.keyboard.press('Delete');
    expect(await symbols(page)).not.toContain('AAPL');
    await page.keyboard.press('Control+z');
    expect(await symbols(page)).toContain('AAPL');
    expect(await symbols(page)).not.toContain('TCS.NS');
    await page.getByTestId('watchlist-undo').getByRole('button', { name: 'Undo' }).focus();
    await page.keyboard.press('Control+z');
    expect(await symbols(page)).toEqual(DEFAULTS);
  });

  test('the offer stays until it is dismissed', async ({ page }) => {
    await remove(page, 'TCS.NS');
    await page.waitForTimeout(6000);
    await expect(page.getByTestId('watchlist-undo')).toBeVisible();
    await page.getByTestId('watchlist-undo').getByRole('button', { name: 'Dismiss' }).click();
    await expect(page.getByTestId('watchlist-undo')).toHaveCount(0);
  });

  test('a removed symbol stops streaming only when no list holds it', async ({ page }) => {
    await newList(page, 'Mine');
    await add(page, 'AAPL');
    await remove(page, 'AAPL');
    expect(await calls(page, 'unsubscribe_symbols')).toEqual([]);
    await choose(page, 'Watchlist');
    await remove(page, 'AAPL');
    await expect.poll(() => calls(page, 'unsubscribe_symbols')).toEqual([{ symbols: ['AAPL'] }]);
  });
});

test.describe('More than one list', () => {
  test.beforeEach(async ({ page }) => { await logCommands(page); await open(page); });

  test('a new list starts empty, offers to add, and keeps its own symbols across a reload', async ({ page }) => {
    await newList(page, 'Crypto');
    await expect(panel(page)).toContainText('This list is empty.');
    await panel(page).getByRole('button', { name: 'Add a symbol' }).click();
    await page.getByTestId('watchlist-symbol-input').fill('BTCUSD');
    await page.getByTestId('watchlist-confirm-add').click();
    await expect(item(page, 'BTCUSD')).toBeVisible();
    await choose(page, 'Watchlist');
    expect(await symbols(page)).toEqual(DEFAULTS);
    await choose(page, 'Crypto');
    await page.reload();
    await page.waitForLoadState('networkidle');
    await expect(page.getByTestId('watchlist-list-select').locator('option:checked')).toHaveText('Crypto');
    expect(await symbols(page)).toEqual(['BTCUSD']);
  });

  test('switching lists keeps every symbol streaming', async ({ page }) => {
    await newList(page, 'Empty one');
    await choose(page, 'Watchlist');
    await choose(page, 'Empty one');
    await page.waitForTimeout(500);
    expect(await calls(page, 'unsubscribe_symbols')).toEqual([]);
  });

  test('names must be there and be different; Escape gives up', async ({ page }) => {
    await newList(page, 'watchlist');
    await expect(page.getByTestId('watchlist-name-error')).toHaveText('There is already a list with this name.');
    await page.getByTestId('watchlist-name-input').fill('   ');
    await page.getByTestId('watchlist-name-save').click();
    await expect(page.getByTestId('watchlist-name-error')).toHaveText('Give the list a name.');
    await page.getByTestId('watchlist-name-input').press('Escape');
    await expect(page.getByTestId('watchlist-name-form')).toHaveCount(0);
    await expect(page.getByTestId('watchlist-list-menu')).toBeFocused();
  });

  test('a list can be renamed', async ({ page }) => {
    await page.getByTestId('watchlist-list-menu').click();
    await page.getByTestId('watchlist-list-rename').click();
    await expect(page.getByTestId('watchlist-name-input')).toHaveValue('Watchlist');
    await page.getByTestId('watchlist-name-input').fill('India and US');
    await page.getByTestId('watchlist-name-save').click();
    await expect(page.getByTestId('watchlist-list-select').locator('option:checked')).toHaveText('India and US');
    expect(await symbols(page)).toEqual(DEFAULTS);
  });

  test('a deleted list can be brought back; the last one cannot be deleted', async ({ page }) => {
    await page.getByTestId('watchlist-list-menu').click();
    await expect(page.getByTestId('watchlist-list-delete')).toHaveAttribute('aria-disabled', 'true');
    await page.keyboard.press('Escape');
    await newList(page, 'Crypto');
    await add(page, 'BTCUSD');
    await page.getByTestId('watchlist-list-menu').click();
    await page.getByTestId('watchlist-list-delete').click();
    await expect(page.getByTestId('watchlist-list-select').locator('option')).toHaveText(['Watchlist']);
    await expect(page.getByTestId('watchlist-undo')).toContainText('Deleted the list Crypto.');
    await page.getByTestId('watchlist-undo').getByRole('button', { name: 'Undo' }).click();
    await expect(page.getByTestId('watchlist-list-select').locator('option:checked')).toHaveText('Crypto');
    expect(await symbols(page)).toEqual(['BTCUSD']);
  });

  test('the command bar adds to and removes from the list shown', async ({ page }) => {
    await newList(page, 'Mine');
    const bar = page.getByTestId('command-bar-input');
    await bar.fill('ADD AAPL');
    await bar.press('Enter');
    await expect(item(page, 'AAPL')).toBeVisible({ timeout: 8000 });
    await bar.fill('RM AAPL');
    await bar.press('Enter');
    await expect(item(page, 'AAPL')).toHaveCount(0);
    await choose(page, 'Watchlist');
    expect(await symbols(page)).toEqual(DEFAULTS);
  });
});

test('a watchlist saved before there were lists becomes the list "Watchlist"', async ({ page }) => {
  await page.addInitScript(() => {
    if (sessionStorage.getItem('old')) return;
    localStorage.setItem('market-storage', JSON.stringify({ state: { watchlist: ['AAPL', 'TSLA'], providerPrefs: {} }, version: 0 }));
    sessionStorage.setItem('old', '1');
  });
  await open(page);
  await expect(page.getByTestId('watchlist-list-select').locator('option')).toHaveText(['Watchlist']);
  expect(await symbols(page)).toEqual(['AAPL', 'TSLA']);
});

test.describe('Chosen columns', () => {
  test.beforeEach(async ({ page }) => { await open(page); });
  const header = (page: Page, name: string) => panel(page).getByRole('columnheader', { name });

  test('columns can be added and hidden, and the choice survives a reload', async ({ page }) => {
    await expect(header(page, 'Bid')).toHaveCount(0);
    await page.getByTestId('watchlist-columns').click();
    await expect(page.getByTestId('watchlist-column-symbol')).toHaveCount(0);
    await page.getByTestId('watchlist-column-bid').click();
    await page.getByTestId('watchlist-column-volume').click();
    await page.getByTestId('watchlist-column-change').click();
    await page.keyboard.press('Escape');
    await expect(header(page, 'Bid')).toHaveCount(1);
    await expect(header(page, 'Volume')).toHaveCount(1);
    await expect(header(page, 'Chg%')).toHaveCount(0);
    await expect(item(page, 'AAPL')).toContainText('150.00');
    await page.reload();
    await page.waitForLoadState('networkidle');
    await expect(header(page, 'Bid')).toHaveCount(1);
    await expect(header(page, 'Chg%')).toHaveCount(0);
    await page.getByTestId('watchlist-columns').click();
    await page.getByTestId('watchlist-columns-reset').click();
    await expect(header(page, 'Bid')).toHaveCount(0);
    await expect(header(page, 'Chg%')).toHaveCount(1);
  });

  test('a column that does not fit starts out of sight, never half under the buttons', async ({ page }) => {
    await page.setViewportSize({ width: 1024, height: 700 });
    await page.getByTestId('watchlist-columns').click();
    for (const column of ['bid', 'ask', 'volume', 'updated']) await page.getByTestId(`watchlist-column-${column}`).click();
    await page.keyboard.press('Escape');
    const cut = () => panel(page).locator('table').evaluate((table) => {
      const box = table.parentElement!.getBoundingClientRect();
      const heads = [...table.querySelectorAll<HTMLElement>('thead th')];
      const actions = heads.pop()!.getBoundingClientRect();
      // Text, not the room kept after it, is what must not be cut.
      return heads.filter((th) => {
        const range = document.createRange();
        range.selectNodeContents(th);
        const text = range.getBoundingClientRect();
        const styled = parseFloat(getComputedStyle(th).paddingRight) || 0;
        const left = th.getBoundingClientRect().left;
        const right = th.getBoundingClientRect().right - styled;
        return text.width > 0 && left < actions.left - 1 && right > actions.left + 1 && actions.left < box.right + 1;
      }).map((th) => th.textContent);
    });
    await expect.poll(cut).toEqual([]);
  });

  test('headers sort, and a third press returns to your own order', async ({ page }) => {
    await page.getByTestId('watchlist-sort-symbol').click();
    expect(await symbols(page)).toEqual([...DEFAULTS].sort((a, b) => a.localeCompare(b)));
    await page.getByTestId('watchlist-sort-symbol').click();
    expect(await symbols(page)).toEqual([...DEFAULTS].sort((a, b) => b.localeCompare(a)));
    await page.getByTestId('watchlist-sort-symbol').click();
    expect(await symbols(page)).toEqual(DEFAULTS);
  });
});

test.describe('Watchlist states and keyboard', () => {
  test('quotes show as loading until the first read answers', async ({ page }) => {
    await faultAtStart(page, 'get_quote', { delayMs: 2500 });
    await page.goto('/');
    await expect(page.getByTestId('watchlist-quote-loading').first()).toBeVisible();
    await expect(page.getByTestId('watchlist-price-AAPL')).toHaveText('150.20', { timeout: 8000 });
    await expect(page.getByTestId('watchlist-quote-loading')).toHaveCount(0);
  });

  test('quotes that cannot be read say why and can be tried again', async ({ page }) => {
    await faultAtStart(page, 'get_quote', { error: 'feed unreachable' });
    await open(page);
    const failed = page.getByTestId('watchlist-quote-error');
    await expect(failed).toContainText('Could not read quotes: feed unreachable');
    await expect(item(page, 'AAPL')).toContainText('No quote');
    await fault(page, 'get_quote', null);
    await failed.getByRole('button', { name: 'Try again' }).click();
    await expect(failed).toHaveCount(0);
    await expect(page.getByTestId('watchlist-price-AAPL')).toHaveText('150.20');
  });

  test('an open source menu stays open while the feeds are read again', async ({ page }) => {
    await logCommands(page);
    await open(page);
    await page.getByTestId('feed-badge-TCS.NS').click();
    await expect(page.getByTestId('feed-menu')).toBeVisible();
    const reads = async () => (await calls(page, 'get_symbol_feeds')).length;
    const before = await reads();
    await expect.poll(reads, { timeout: 9000 }).toBeGreaterThan(before);
    await page.waitForTimeout(200);
    await expect(page.getByTestId('feed-menu')).toBeVisible();
  });

  test('arrows move between rows and Enter chooses the symbol', async ({ page }) => {
    await open(page);
    await item(page, 'RELIANCE.NS').focus();
    await page.keyboard.press('ArrowDown');
    await expect(item(page, 'TCS.NS')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(item(page, 'TCS.NS')).toHaveAttribute('aria-selected', 'true');
    await expect(page.getByTestId('order-symbol-input')).toHaveValue('TCS.NS');
  });

  for (const scheme of ['light', 'dark'] as const) {
    test(`passes the accessibility checks, ${scheme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
      await open(page);
      const found: string[] = [...await violations(page)];
      await page.getByTestId('watchlist-columns').click();
      found.push(...await violations(page));
      await page.keyboard.press('Escape');
      await remove(page, 'TCS.NS');
      found.push(...await violations(page));
      await newList(page, 'Watchlist');
      found.push(...await violations(page));
      await page.getByTestId('watchlist-name-input').fill('Empty');
      await page.getByTestId('watchlist-name-save').click();
      found.push(...await violations(page));
      expect(found).toEqual([]);
    });
  }
});
