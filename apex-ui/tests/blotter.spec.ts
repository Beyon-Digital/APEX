import { expect, test, type Page } from '@playwright/test';
import { arm, calls, connectZerodha, fault, faultAtStart, logCommands, mock, open, order, violations } from './tradeHelpers';

test.use({ timezoneId: 'Asia/Kolkata', locale: 'en-IN', viewport: { width: 1440, height: 900 } });

const blotter = (page: Page) => page.getByTestId('order-blotter');
const rows = (page: Page) => blotter(page).getByTestId('blotter-row');
const row = (page: Page, id: string) => blotter(page).locator(`[data-testid="blotter-row"][data-order-id="${id}"]`);

async function openBlotter(page: Page) {
  await page.getByTestId('tab-blotter').click();
  await expect(blotter(page)).toBeVisible();
}

async function withOrders(page: Page, list: ReturnType<typeof order>[]) {
  await open(page);
  await mock(page, 'setMockOrders', list);
  await openBlotter(page);
  await blotter(page).getByTestId('blotter-refresh').click();
  await expect(rows(page).first()).toBeVisible();
}

test.describe('Blotter states', () => {
  test('shows placeholder rows while orders are loading', async ({ page }) => {
    await faultAtStart(page, 'get_orders', { delayMs: 2500 });
    await page.goto('/');
    await openBlotter(page);
    await expect(blotter(page).getByTestId('grid-loading')).toBeVisible();
    await expect(blotter(page).getByTestId('grid-empty')).toBeVisible({ timeout: 8000 });
  });

  test('an empty blotter says so and leads to the order ticket', async ({ page }) => {
    await open(page);
    await openBlotter(page);
    await expect(blotter(page).getByTestId('grid-empty')).toContainText('No orders yet.');
    await blotter(page).getByRole('button', { name: 'Place an order' }).click();
    await expect(page.getByTestId('order-entry-panel')).toBeVisible();
    await expect(page.getByTestId('order-symbol-input')).toBeFocused();
  });

  test('a failed read says why and can be tried again', async ({ page }) => {
    await faultAtStart(page, 'get_orders', { error: 'journal is locked' });
    await open(page);
    await openBlotter(page);
    await expect(blotter(page).getByRole('alert')).toContainText('journal is locked');
    await expect(blotter(page).getByTestId('grid-empty')).toHaveCount(0);
    await fault(page, 'get_orders', null);
    await blotter(page).getByRole('button', { name: 'Try again' }).click();
    await expect(blotter(page).getByTestId('grid-empty')).toBeVisible();
    await expect(blotter(page).getByRole('alert')).toHaveCount(0);
  });

  test('keeps the rows it has when a later read fails, and says they may be old', async ({ page }) => {
    await withOrders(page, [order({ id: 'a1' })]);
    await fault(page, 'get_orders', { error: 'journal is locked' });
    await blotter(page).getByTestId('blotter-refresh').click();
    await expect(blotter(page).getByRole('alert')).toContainText('may be out of date');
    await expect(rows(page)).toHaveCount(1);
  });
});

test.describe('Blotter rows', () => {
  test('every time carries its time zone', async ({ page }) => {
    await withOrders(page, [order({ id: 'a1', created_at: '2025-03-04T08:30:05Z', updated_at: '2025-03-04T08:30:05Z' })]);
    await expect(row(page, 'a1').getByTestId('blotter-time')).toHaveText('04 Mar 2025, 14:00:05 IST');
  });

  test('a rejected order shows its whole reason', async ({ page }) => {
    const reason = 'Risk check failed: order value 1,200,000.00 is above the limit of 500,000.00 for a single order';
    await withOrders(page, [order({ id: 'a1', status: 'Rejected', rejection_reason: reason })]);
    const detail = blotter(page).getByTestId('blotter-rejection-reason');
    await expect(detail).toHaveText(reason);
    expect(await detail.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
  });

  test('order events change the rows without waiting for a read, and a slow read cannot undo them', async ({ page }) => {
    const at = (seconds: number) => new Date(Date.now() - 60_000 + seconds * 1000).toISOString();
    await withOrders(page, [order({ id: 'a1', created_at: at(0), updated_at: at(0) })]);
    await fault(page, 'get_orders', { error: 'no reads now' });
    await mock(page, 'emitOrderUpdate', order({ id: 'b2', symbol: 'TCS.NS', created_at: at(1), updated_at: at(1) }));
    await expect(row(page, 'b2')).toBeVisible({ timeout: 1500 });
    await mock(page, 'emitOrderUpdate', order({ id: 'a1', status: 'Filled', filled_qty: 10, avg_price: 99.5, created_at: at(0), updated_at: at(5) }));
    await expect(row(page, 'a1')).toContainText('Filled', { timeout: 1500 });
    // The next read still returns the older copy of a1 and has never heard of b2.
    await fault(page, 'get_orders', null);
    await blotter(page).getByTestId('blotter-refresh').click();
    await expect(blotter(page).getByRole('alert')).toHaveCount(0);
    await expect(row(page, 'a1')).toContainText('Filled');
    await expect(row(page, 'b2')).toBeVisible();
  });

  test('a long history only draws the rows in view, and the keyboard reaches the end', async ({ page }) => {
    const start = Date.parse('2026-01-01T00:00:00Z');
    await withOrders(page, Array.from({ length: 600 }, (_, i) => {
      const at = new Date(start + i * 1000).toISOString();
      return order({ id: `n${i}`, status: 'Filled', created_at: at, updated_at: at });
    }));
    expect(await rows(page).count()).toBeLessThan(80);
    expect((await rows(page).first().boundingBox())!.height).toBeCloseTo(28, 0);
    // Newest first.
    await expect(rows(page).first()).toHaveAttribute('data-order-id', 'n599');
    await rows(page).first().focus();
    await page.keyboard.press('End');
    await expect(row(page, 'n0')).toBeFocused();
    await expect(row(page, 'n0')).toBeInViewport();
    await page.keyboard.press('Home');
    await expect(row(page, 'n599')).toBeFocused();
  });

  test('the keyboard moves between rows, opens the audit trail and comes back', async ({ page }) => {
    const at = (seconds: number) => new Date(1_700_000_000_000 + seconds * 1000).toISOString();
    await withOrders(page, [order({ id: 'old', created_at: at(0) }), order({ id: 'new', created_at: at(9) })]);
    // One row in the tab order.
    await expect(blotter(page).locator('[data-testid="blotter-row"][tabindex="0"]')).toHaveCount(1);
    await row(page, 'new').focus();
    await page.keyboard.press('ArrowDown');
    await expect(row(page, 'old')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('order-audit-drawer')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('order-audit-drawer')).toHaveCount(0);
    await expect(row(page, 'old')).toBeFocused();
    await page.keyboard.press('Tab');
    await expect(page.getByTestId('blotter-audit-old')).toBeFocused();
  });

  test('sorting by a column is announced', async ({ page }) => {
    await withOrders(page, [order({ id: 'a1', symbol: 'TCS.NS' }), order({ id: 'b2', symbol: 'AAPL' })]);
    const header = blotter(page).getByRole('columnheader', { name: 'Symbol' });
    await header.getByRole('button').click();
    await expect(header).toHaveAttribute('aria-sort', 'ascending');
    await expect(rows(page).first()).toHaveAttribute('data-order-id', 'b2');
  });
});

test.describe('Blotter filters', () => {
  const list = [
    order({ id: 'open', symbol: 'RELIANCE.NS', side: 'Buy', status: 'Open', created_at: '2025-03-04T04:00:00Z' }),
    order({ id: 'filled', symbol: 'TCS.NS', side: 'Sell', status: 'Filled', broker_id: 'zerodha', created_at: '2025-03-05T04:00:00Z' }),
    order({ id: 'rejected', symbol: 'AAPL', side: 'Buy', status: 'Rejected', created_at: '2025-03-06T18:45:00Z' }),
  ];

  test('by status and symbol, with a way out when nothing matches', async ({ page }) => {
    await withOrders(page, list);
    await blotter(page).getByTestId('blotter-filter-status').selectOption('working');
    await expect(rows(page)).toHaveCount(1);
    await expect(row(page, 'open')).toBeVisible();
    await expect(blotter(page).getByTestId('blotter-count')).toHaveText('1 of 3 orders');
    await blotter(page).getByTestId('blotter-filter-symbol').fill('tcs');
    await expect(blotter(page).getByTestId('grid-empty')).toContainText('No orders match these filters.');
    await blotter(page).getByRole('button', { name: 'Clear filters' }).click();
    await expect(rows(page)).toHaveCount(3);
  });

  test('by side, broker and local dates, kept while other tabs are open', async ({ page }) => {
    await withOrders(page, list);
    await blotter(page).getByTestId('blotter-filters').click();
    const panel = page.getByTestId('blotter-filter-panel');
    await expect(panel.getByLabel('From date (IST)')).toBeVisible();
    await panel.getByTestId('blotter-filter-side').selectOption('Sell');
    await expect(rows(page)).toHaveCount(1);
    await panel.getByTestId('blotter-filter-side').selectOption('all');
    await panel.getByTestId('blotter-filter-broker').selectOption('zerodha');
    await expect(row(page, 'filled')).toBeVisible();
    await expect(rows(page)).toHaveCount(1);
    await panel.getByTestId('blotter-filter-broker').selectOption('all');
    // 18:45 UTC on the 6th is already the 7th in India.
    await panel.getByLabel('From date (IST)').fill('2025-03-07');
    await panel.getByLabel('To date (IST)').fill('2025-03-07');
    await expect(rows(page)).toHaveCount(1);
    await expect(row(page, 'rejected')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(panel).toHaveCount(0);
    await expect(blotter(page).getByTestId('blotter-filters')).toContainText('2');
    await page.getByTestId('tab-chart').click();
    await openBlotter(page);
    await expect(rows(page)).toHaveCount(1);
  });
});

test.describe('Cancelling', () => {
  test('a failed cancel says why and can be tried again', async ({ page }) => {
    await withOrders(page, [order({ id: 'a1' })]);
    await fault(page, 'cancel_order', { error: 'broker did not answer', times: 1 });
    await page.getByTestId('blotter-cancel-a1').click();
    await expect(blotter(page).getByTestId('blotter-action-error')).toContainText('broker did not answer');
    await blotter(page).getByTestId('blotter-action-error').getByRole('button', { name: 'Try again' }).click();
    await expect(row(page, 'a1')).toContainText('Cancelled');
    await expect(blotter(page).getByTestId('blotter-action-error')).toHaveCount(0);
    await expect(page.getByTestId('blotter-cancel-a1')).toHaveCount(0);
  });

  test('cancel all asks first, lists the orders, and reports what could not be cancelled', async ({ page }) => {
    await logCommands(page);
    await withOrders(page, [
      order({ id: 'a1' }), order({ id: 'b2', symbol: 'TCS.NS' }), order({ id: 'c3', status: 'Filled' }),
      order({ id: 'z9', symbol: 'INFY.NS', broker_id: 'zerodha' }),
    ]);
    await blotter(page).getByTestId('blotter-cancel-all').click();
    const dialog = page.getByRole('alertdialog');
    await expect(dialog.getByTestId('cancel-all-row')).toHaveCount(3);
    await expect(dialog).toContainText('1 of them is live');
    await expect(dialog).toContainText('does not halt trading');
    await expect(dialog.getByTestId('confirm-cancel')).toBeFocused();
    await page.keyboard.press('Escape');
    expect(await calls(page, 'cancel_order')).toHaveLength(0);

    await fault(page, 'cancel_order', { error: 'exchange closed', times: 1 });
    await blotter(page).getByTestId('blotter-cancel-all').click();
    await dialog.getByTestId('confirm-accept').click();
    await expect(dialog.getByTestId('cancel-all-row')).toHaveCount(1);
    await expect(dialog).toContainText('exchange closed');
    await expect(dialog).toContainText('2 cancelled, 1 not cancelled');
    await dialog.getByTestId('confirm-accept').click();
    await expect(dialog).toHaveCount(0);
    expect(await calls(page, 'cancel_order')).toHaveLength(4);
    await expect(rows(page).filter({ hasText: 'Cancelled' })).toHaveCount(3);
    await expect(blotter(page).getByTestId('blotter-cancel-all')).toBeDisabled();
  });

  test('cancel all keeps to what the filters show', async ({ page }) => {
    await logCommands(page);
    await withOrders(page, [order({ id: 'a1' }), order({ id: 'b2', symbol: 'TCS.NS' })]);
    await blotter(page).getByTestId('blotter-filter-symbol').fill('TCS');
    await expect(blotter(page).getByTestId('blotter-cancel-all')).toContainText('Cancel shown (1)');
    await blotter(page).getByTestId('blotter-cancel-all').click();
    await page.getByRole('alertdialog').getByTestId('confirm-accept').click();
    await expect(page.getByRole('alertdialog')).toHaveCount(0);
    expect(await calls(page, 'cancel_order')).toEqual([{ orderId: 'b2', brokerId: 'paper' }]);
  });
});

for (const scheme of ['light', 'dark'] as const) {
  test(`the blotter with orders, and its dialogs, pass the accessibility checks in ${scheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    await withOrders(page, [
      order({ id: 'a1' }), order({ id: 'b2', symbol: 'TCS.NS', side: 'Sell', status: 'Filled' }),
      order({ id: 'c3', symbol: 'INFY.NS', status: 'Rejected', rejection_reason: 'Insufficient funds' }),
      order({ id: 'z4', symbol: 'AAPL', broker_id: 'zerodha', status: 'Cancelled' }),
      order({ id: 'z5', symbol: 'MSFT', broker_id: 'zerodha' }),
    ]);
    await row(page, 'a1').focus();
    expect(await violations(page)).toEqual([]);
    await blotter(page).getByTestId('blotter-filters').click();
    expect(await violations(page)).toEqual([]);
    await page.keyboard.press('Escape');
    await blotter(page).getByTestId('blotter-cancel-all').click();
    expect(await violations(page)).toEqual([]);
    await page.keyboard.press('Escape');
    await page.getByTestId('blotter-modify-z5').click();
    expect(await violations(page)).toEqual([]);
  });
}

test.describe('Modifying', () => {
  test('a paper limit order: quantity and price, with errors kept in view', async ({ page }) => {
    await logCommands(page);
    await withOrders(page, [order({ id: 'a1', quantity: 5, price: 100 })]);
    await page.getByTestId('blotter-modify-a1').click();
    const dialog = page.getByRole('alertdialog');
    await expect(dialog.getByLabel('Quantity')).toBeFocused();
    await expect(dialog.getByTestId('confirm-accept')).toBeDisabled();
    await dialog.getByLabel('Quantity').fill('0');
    await expect(dialog.getByTestId('confirm-accept')).toBeDisabled();
    await dialog.getByLabel('Quantity').fill('8');
    await dialog.getByLabel('Limit price').fill('101');
    await fault(page, 'modify_order', { error: 'price outside the band', times: 1 });
    await dialog.getByTestId('confirm-accept').click();
    await expect(dialog.getByRole('alert')).toContainText('price outside the band');
    await dialog.getByTestId('confirm-accept').click();
    await expect(dialog).toHaveCount(0);
    await expect(row(page, 'a1')).toContainText('101.00');
    expect((await calls(page, 'modify_order')).at(-1)).toEqual({ orderId: 'a1', newQuantity: 8, newPrice: 101, brokerId: 'paper' });
  });

  test('only what changed is sent, and a stop trigger cannot be changed', async ({ page }) => {
    await logCommands(page);
    await withOrders(page, [order({ id: 'a1', order_type: 'Stop', price: null, stop_price: 90 })]);
    await page.getByTestId('blotter-modify-a1').click();
    const dialog = page.getByRole('alertdialog');
    await expect(dialog.getByLabel('Limit price')).toHaveCount(0);
    await expect(dialog).toContainText('The stop trigger cannot be changed');
    await dialog.getByLabel('Quantity').fill('3');
    await dialog.getByLabel('Quantity').press('Enter');
    await expect(dialog).toHaveCount(0);
    expect(await calls(page, 'modify_order')).toEqual([{ orderId: 'a1', newQuantity: 3, newPrice: null, brokerId: 'paper' }]);
  });

  test('a live order needs live trading armed and a second look', async ({ page }) => {
    await logCommands(page);
    await open(page);
    await connectZerodha(page);
    await mock(page, 'setMockOrders', [order({ id: 'z1', broker_id: 'zerodha', quantity: 5 })]);
    await openBlotter(page);
    await blotter(page).getByTestId('blotter-refresh').click();
    await page.getByTestId('blotter-modify-z1').click();
    const dialog = page.getByTestId('modify-order-dialog');
    await expect(dialog).toHaveAttribute('data-mode', 'live');
    await dialog.getByLabel('Quantity').fill('7');
    await expect(dialog).toContainText('Live trading is not armed');
    await expect(dialog.getByTestId('confirm-accept')).toBeDisabled();
    await dialog.getByTestId('modify-arm').click();
    await page.getByRole('alertdialog').filter({ hasText: 'Arm live trading?' }).getByTestId('confirm-accept').click();
    await expect(dialog.getByTestId('confirm-accept')).toHaveText('Review change');
    await dialog.getByLabel('Quantity').press('Enter');
    await expect(dialog).toContainText('5 to 7');
    expect(await calls(page, 'modify_order')).toHaveLength(0);
    await expect(dialog.getByTestId('confirm-cancel')).toBeFocused();
    await expect(dialog.getByTestId('confirm-accept')).toHaveText('Modify live order');
    await dialog.getByTestId('confirm-accept').click();
    await expect(dialog).toHaveCount(0);
    expect(await calls(page, 'modify_order')).toEqual([{ orderId: 'z1', newQuantity: 7, newPrice: null, brokerId: 'zerodha' }]);
  });

  test('disarming during the review stops the change', async ({ page }) => {
    await open(page);
    await arm(page);
    await mock(page, 'setMockOrders', [order({ id: 'z1', broker_id: 'zerodha', quantity: 5 })]);
    await openBlotter(page);
    await blotter(page).getByTestId('blotter-refresh').click();
    await page.getByTestId('blotter-modify-z1').click();
    const dialog = page.getByTestId('modify-order-dialog');
    await dialog.getByLabel('Quantity').fill('7');
    await dialog.getByTestId('confirm-accept').click();
    await mock(page, 'disarm');
    await expect(dialog.getByTestId('confirm-accept')).toBeDisabled({ timeout: 8000 });
    await expect(dialog).toContainText('Live trading is not armed');
  });

  test('finished orders offer neither cancel nor modify', async ({ page }) => {
    await withOrders(page, [order({ id: 'a1', status: 'Filled' })]);
    await expect(page.getByTestId('blotter-modify-a1')).toHaveCount(0);
    await expect(page.getByTestId('blotter-cancel-a1')).toHaveCount(0);
    await expect(page.getByTestId('blotter-audit-a1')).toBeVisible();
  });
});
