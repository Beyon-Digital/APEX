import { expect, test, type Page } from '@playwright/test';
import { fault, faultAtStart, mock, open, violations } from './tradeHelpers';

const panel = (page: Page) => page.getByTestId('order-book-panel');
const canvas = (page: Page) => panel(page).getByRole('img');
async function book(page: Page) {
  await page.getByTestId('tab-book').click();
  await expect(panel(page)).toBeVisible();
}

test.describe('The order book says what its depth is', () => {
  test.beforeEach(async ({ page }) => { await open(page); });

  test('estimated depth is called estimated, above the picture and in its description', async ({ page }) => {
    await book(page);
    const note = page.getByTestId('book-estimated');
    await expect(note).toContainText('Estimated depth, not a real order book.');
    await expect(note).toContainText('made up these levels around the last quote');
    await expect(note).not.toContainText('placeholders');
    await expect(page.getByTestId('book-source')).toHaveText('Estimated');
    await expect(canvas(page)).toHaveAttribute('aria-label', /^Estimated depth for RELIANCE\.NS/);
  });

  test('real depth says where it is from, with no warning', async ({ page }) => {
    await mock(page, 'setMockOrderBook', { source: 'binance' });
    await book(page);
    await expect(page.getByTestId('book-source')).toHaveText('Real depth from Binance');
    await expect(page.getByTestId('book-estimated')).toHaveCount(0);
    await expect(canvas(page)).toHaveAttribute('aria-label', /^Depth for RELIANCE\.NS/);
  });

  test('a source nobody vouches for counts as estimated', async ({ page }) => {
    await mock(page, 'setMockOrderBook', { source: 'something_new' });
    await book(page);
    await expect(page.getByTestId('book-estimated')).toBeVisible();
  });

  test('no levels at all says so and offers another read', async ({ page }) => {
    await mock(page, 'setMockOrderBook', { bids: [], asks: [] });
    await book(page);
    await expect(panel(page)).toContainText('No depth for RELIANCE.NS.');
    await mock(page, 'setMockOrderBook', null);
    await panel(page).getByRole('button', { name: 'Try again' }).click();
    await expect(canvas(page)).toBeVisible();
  });

  test('a failed read keeps the last book, marked old, and recovers', async ({ page }) => {
    await book(page);
    await expect(canvas(page)).toBeVisible();
    await fault(page, 'get_order_book', { error: 'depth feed closed' });
    const failed = panel(page).getByRole('alert');
    await expect(failed).toContainText('This book is out of date: depth feed closed', { timeout: 8000 });
    await expect(canvas(page)).toBeVisible();
    // Another symbol must not be shown with this one's depth.
    await page.getByTestId('book-symbol-select').selectOption('TCS.NS');
    await expect(canvas(page)).toHaveCount(0);
    await expect(panel(page).getByRole('alert')).toContainText('Could not read the order book for TCS.NS: depth feed closed');
    await fault(page, 'get_order_book', null);
    await panel(page).getByRole('button', { name: 'Try again' }).click();
    await expect(canvas(page)).toHaveAttribute('aria-label', /TCS\.NS/);
  });
});

test('while loading it shows a placeholder; with no quote, even the prices are suspect', async ({ page }) => {
  await faultAtStart(page, 'get_quote', { error: 'no feed' });
  await faultAtStart(page, 'get_order_book', { delayMs: 1500 });
  await page.goto('/');
  await book(page);
  await expect(page.getByTestId('book-loading')).toBeVisible();
  await expect(page.getByTestId('book-estimated')).toContainText('APEX has no quote for RELIANCE.NS, so even the prices may be placeholders.', { timeout: 8000 });
});

for (const scheme of ['light', 'dark'] as const) {
  test(`the order book passes the accessibility checks, ${scheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    await open(page);
    await book(page);
    await expect(canvas(page)).toBeVisible();
    const found: string[] = [...await violations(page)];
    await fault(page, 'get_order_book', { error: 'depth feed closed' });
    await expect(panel(page).getByRole('alert')).toBeVisible({ timeout: 8000 });
    found.push(...await violations(page));
    expect(found).toEqual([]);
  });
}
