import { expect, test, type Page } from '@playwright/test';
import { arm, calls, connectZerodha, fault, faultAtStart, logCommands, mock, open, order, position, violations } from './tradeHelpers';

test.use({ viewport: { width: 1440, height: 900 } });

const panel = (page: Page) => page.getByTestId('positions-panel');
const row = (page: Page, symbol: string, broker = 'paper') => panel(page).locator(`[data-testid="position-row"][data-position="${broker}:${symbol}"]`);
const dialog = (page: Page) => page.getByTestId('close-position-dialog');

async function withPositions(page: Page, list: ReturnType<typeof position>[]) {
  await open(page);
  await mock(page, 'setMockPositions', list);
  await expect(panel(page).getByTestId('position-row')).toHaveCount(list.length, { timeout: 8000 });
}

test.describe('Positions states', () => {
  test('shows placeholder rows while loading, then says there are none', async ({ page }) => {
    await faultAtStart(page, 'get_positions', { delayMs: 2500 });
    await page.goto('/');
    await expect(panel(page).getByTestId('grid-loading')).toBeVisible();
    await expect(panel(page).getByTestId('grid-empty')).toContainText('No open positions.', { timeout: 8000 });
    await panel(page).getByRole('button', { name: 'Place an order' }).click();
    await expect(page.getByTestId('order-symbol-input')).toBeFocused();
  });

  test('a failed read says why and can be tried again', async ({ page }) => {
    await faultAtStart(page, 'get_positions', { error: 'broker unreachable' });
    await open(page);
    await expect(panel(page).getByRole('alert')).toContainText('broker unreachable');
    await expect(panel(page).getByTestId('grid-empty')).toHaveCount(0);
    await fault(page, 'get_positions', null);
    await panel(page).getByRole('button', { name: 'Try again' }).click();
    await expect(panel(page).getByTestId('grid-empty')).toBeVisible();
  });

  test('keeps the positions it has when a later read fails, and says they may be old', async ({ page }) => {
    await withPositions(page, [position({ symbol: 'AAPL' })]);
    await fault(page, 'get_positions', { error: 'broker unreachable' });
    await expect(panel(page).getByRole('alert')).toContainText('may be out of date', { timeout: 8000 });
    await expect(row(page, 'AAPL')).toBeVisible();
  });
});

test.describe('Positions rows', () => {
  test('show direction in words, last price, value with its currency, and the broker', async ({ page }) => {
    await withPositions(page, [
      position({ symbol: 'AAPL', quantity: 10 }),
      position({ symbol: 'NHPC.NS', quantity: 4000, side: 'Sell', broker_id: 'zerodha', pnl: -50, pnl_pct: -0.4 }),
    ]);
    const apple = row(page, 'AAPL');
    await expect(apple).toContainText('Long');
    // The mock quotes every symbol at 150.20.
    await expect(apple.getByTestId('position-last')).toContainText('150.20');
    await expect(apple.getByTestId('position-value')).toHaveText('1,502.00 USD');
    await expect(apple.getByTestId('position-broker')).toHaveText('Paper Trading');
    const nhpc = row(page, 'NHPC.NS', 'zerodha');
    await expect(nhpc).toContainText('Short');
    await expect(nhpc.getByTestId('position-value')).toHaveText('6,00,800.00 INR');
    await expect(nhpc.getByTestId('position-broker')).toHaveText('Zerodha Kite');
  });

  test('the same symbol at two brokers stays two positions', async ({ page }) => {
    await withPositions(page, [position({ symbol: 'AAPL' }), position({ symbol: 'AAPL', broker_id: 'zerodha', quantity: 2 })]);
    await expect(row(page, 'AAPL')).toBeVisible();
    await expect(row(page, 'AAPL', 'zerodha')).toBeVisible();
  });

  test('a symbol that is not watched is subscribed so it has a last price', async ({ page }) => {
    await logCommands(page);
    await withPositions(page, [position({ symbol: 'TSLA' })]);
    await expect(row(page, 'TSLA').getByTestId('position-last')).toContainText('150.20');
    const subscribed = await calls<{ symbols: string[] }>(page, 'subscribe_symbols');
    expect(subscribed.some((c) => c.symbols.includes('TSLA'))).toBe(true);
  });
});

/** Cells that the pinned buttons cover part of: a number cut like that reads as a different number. */
const halfCovered = (page: Page) => panel(page).getByRole('grid').evaluate((grid) => {
  const found: string[] = [];
  for (const line of grid.querySelectorAll('tbody tr[data-testid="position-row"]')) {
    const cells = [...line.querySelectorAll('td')];
    const edge = cells.pop()!.getBoundingClientRect().left;
    for (const cell of cells) {
      const box = cell.getBoundingClientRect();
      if (box.left < edge - 1 && box.right > edge + 1) found.push(cell.textContent ?? '');
    }
  }
  return found;
});

for (const width of [1024, 1180, 1280, 1440, 1700]) {
  test(`no value is ever half hidden behind the buttons, at ${width} wide`, async ({ page }) => {
    await page.setViewportSize({ width, height: 800 });
    await withPositions(page, [position({ symbol: 'AAPL', pnl: -1234567.89, quantity: 125000 }), position({ symbol: 'RELIANCE.NS' })]);
    await expect(row(page, 'AAPL').getByTestId('position-last')).toContainText('150.20');
    await expect.poll(() => halfCovered(page)).toEqual([]);
  });
}

test.describe('Closing a position', () => {
  test('previews a market sell, asks, then sends exactly what was previewed', async ({ page }) => {
    await logCommands(page);
    await withPositions(page, [position({ symbol: 'AAPL', quantity: 10 })]);
    await page.getByTestId('position-close-paper-AAPL').click();
    await expect(dialog(page)).toHaveAttribute('data-mode', 'paper');
    await expect(dialog(page)).toContainText('Sell 10 AAPL at market');
    await expect(dialog(page)).toContainText('1,502.00 USD');
    expect(await calls(page, 'place_order')).toHaveLength(0);
    await expect(dialog(page).getByTestId('confirm-cancel')).toBeFocused();
    await dialog(page).getByTestId('confirm-accept').click();
    await expect(dialog(page)).toHaveCount(0);
    const [previewed] = await calls<{ request: unknown }>(page, 'preview_order');
    const [placed] = await calls<{ request: Record<string, unknown> }>(page, 'place_order');
    expect(placed.request).toEqual(previewed.request);
    expect(placed.request).toMatchObject({ symbol: 'AAPL', side: 'sell', order_type: 'market', quantity: 10, broker_id: 'paper', price: null });
    await expect(page.locator('[data-sonner-toast]').filter({ hasText: 'Close order sent' })).toBeVisible();
  });

  test('a short is bought back, and the quantity can be lowered but not raised', async ({ page }) => {
    await logCommands(page);
    await withPositions(page, [position({ symbol: 'AAPL', side: 'Sell', quantity: 10 })]);
    await page.getByTestId('position-close-paper-AAPL').click();
    await expect(dialog(page)).toContainText('Buy 10 AAPL at market');
    const quantity = dialog(page).getByLabel('Quantity to close');
    await quantity.fill('11');
    await expect(dialog(page)).toContainText('The position is 10');
    await expect(dialog(page).getByTestId('confirm-accept')).toBeDisabled();
    await quantity.fill('4');
    await expect(dialog(page).getByTestId('confirm-accept')).toHaveText('Preview');
    await quantity.press('Enter');
    await expect(dialog(page)).toContainText('Buy 4 AAPL at market');
    expect(await calls(page, 'place_order')).toHaveLength(0);
    await dialog(page).getByTestId('confirm-accept').click();
    await expect(dialog(page)).toHaveCount(0);
    const [placed] = await calls<{ request: Record<string, unknown> }>(page, 'place_order');
    expect(placed.request).toMatchObject({ side: 'buy', quantity: 4 });
  });

  test('a live close needs the product chosen and live trading armed, and carries the confirmation', async ({ page }) => {
    await logCommands(page);
    await open(page);
    await connectZerodha(page);
    await mock(page, 'setMockPositions', [position({ symbol: 'NHPC.NS', quantity: 5, broker_id: 'zerodha' })]);
    await page.getByTestId('position-close-zerodha-NHPC.NS').click({ timeout: 8000 });
    await expect(dialog(page)).toHaveAttribute('data-mode', 'live');
    await expect(dialog(page).getByRole('heading')).toContainText('Close live position');
    const product = dialog(page).getByLabel('Product');
    await expect(product).toHaveValue('');
    await expect(dialog(page)).toContainText('the wrong choice opens a new position');
    await expect(dialog(page).getByTestId('confirm-accept')).toBeDisabled();
    await product.selectOption('MIS');
    await dialog(page).getByTestId('confirm-accept').click(); // Preview
    await expect(dialog(page)).toContainText('Live trading is not armed.');
    await expect(dialog(page).getByTestId('confirm-accept')).toHaveText('Preview again');
    await dialog(page).getByTestId('preview-arm').click();
    await page.getByRole('alertdialog').filter({ hasText: 'Arm live trading?' }).getByTestId('confirm-accept').click();
    await dialog(page).getByTestId('confirm-accept').click(); // Preview again
    await expect(dialog(page).getByTestId('confirm-accept')).toHaveText('Send live close order');
    await dialog(page).getByTestId('confirm-accept').click();
    await expect(dialog(page)).toHaveCount(0);
    const [placed] = await calls<{ request: Record<string, unknown>; confirmationId: string }>(page, 'place_order');
    expect(placed.request).toMatchObject({ product: 'MIS', broker_id: 'zerodha', side: 'sell', quantity: 5 });
    expect(placed.confirmationId).toBeTruthy();
  });

  test('a confirmation that expires cannot be sent', async ({ page }) => {
    await open(page);
    await connectZerodha(page);
    await arm(page);
    await mock(page, 'setMockConfirmationTtl', 2);
    await mock(page, 'setMockPositions', [position({ symbol: 'NHPC.NS', quantity: 5, broker_id: 'zerodha' })]);
    await page.getByTestId('position-close-zerodha-NHPC.NS').click({ timeout: 8000 });
    await dialog(page).getByLabel('Product').selectOption('CNC');
    await dialog(page).getByTestId('confirm-accept').click();
    await expect(dialog(page)).toContainText(/Confirmation expires in \d+s/);
    await expect(dialog(page)).toContainText('The confirmation expired', { timeout: 6000 });
    await expect(dialog(page).getByTestId('confirm-accept')).toHaveText('Preview again');
  });

  test('a change in the position voids the preview', async ({ page }) => {
    await withPositions(page, [position({ symbol: 'AAPL', quantity: 10 })]);
    await page.getByTestId('position-close-paper-AAPL').click();
    await expect(dialog(page).getByTestId('confirm-accept')).toHaveText('Send paper close order');
    await mock(page, 'setMockPositions', [position({ symbol: 'AAPL', quantity: 6 })]);
    await expect(dialog(page)).toContainText('The position changed', { timeout: 8000 });
    await expect(dialog(page)).toContainText('now 6');
    await expect(dialog(page).getByTestId('confirm-accept')).toHaveText('Preview again');
    await dialog(page).getByTestId('confirm-accept').click();
    await expect(dialog(page)).toContainText('Sell 6 AAPL at market');
  });

  test('a position that has gone cannot be closed again', async ({ page }) => {
    await withPositions(page, [position({ symbol: 'AAPL' })]);
    await page.getByTestId('position-close-paper-AAPL').click();
    await mock(page, 'setMockPositions', []);
    await expect(dialog(page)).toContainText('This position is no longer open', { timeout: 8000 });
    await expect(dialog(page).getByTestId('confirm-accept')).toBeDisabled();
  });

  test('working orders on the symbol are pointed out', async ({ page }) => {
    await open(page);
    await mock(page, 'setMockOrders', [order({ id: 'a1', symbol: 'AAPL', side: 'Sell' })]);
    await mock(page, 'setMockPositions', [position({ symbol: 'AAPL' })]);
    await page.getByTestId('position-close-paper-AAPL').click({ timeout: 8000 });
    await expect(dialog(page)).toContainText('1 order on AAPL is still working and is not cancelled');
  });

  test('preview and send failures are shown with a way to try again', async ({ page }) => {
    await withPositions(page, [position({ symbol: 'AAPL' })]);
    await fault(page, 'preview_order', { error: 'no quote service', times: 1 });
    await page.getByTestId('position-close-paper-AAPL').click();
    await expect(dialog(page).getByRole('alert')).toContainText('no quote service');
    await dialog(page).getByTestId('confirm-accept').click(); // Preview again
    await expect(dialog(page).getByTestId('confirm-accept')).toHaveText('Send paper close order');
    await fault(page, 'place_order', { error: 'insufficient margin', times: 1 });
    await dialog(page).getByTestId('confirm-accept').click();
    await expect(dialog(page).getByRole('alert')).toContainText('insufficient margin');
    // The preview was used up: it has to be asked for again before anything else is sent.
    await expect(dialog(page).getByTestId('confirm-accept')).toHaveText('Preview again');
  });

  test('a broker that takes no live orders cannot be sent a close', async ({ page }) => {
    await open(page);
    await mock(page, 'setMockPositions', [position({ symbol: 'NHPC.NS', broker_id: 'angel_one' })]);
    const close = page.getByTestId('position-close-angel_one-NHPC.NS');
    await expect(close).toBeDisabled({ timeout: 8000 });
    await expect(close).toHaveAttribute('title', /Live orders are disabled for Angel One/);
  });

  test('a live broker without a session token cannot be sent a close', async ({ page }) => {
    await logCommands(page);
    await open(page);
    await arm(page);
    await mock(page, 'setMockPositions', [position({ symbol: 'NHPC.NS', broker_id: 'zerodha' })]);
    await page.getByTestId('position-close-zerodha-NHPC.NS').click({ timeout: 8000 });
    await expect(dialog(page)).toContainText('needs a session token');
    await expect(dialog(page).getByTestId('confirm-accept')).toBeDisabled();
    expect(await calls(page, 'preview_order')).toHaveLength(0);
  });

  for (const scheme of ['light', 'dark'] as const) {
    test(`positions and the close preview pass the accessibility checks in ${scheme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
      await open(page);
      await connectZerodha(page);
      await mock(page, 'setMockPositions', [position({ symbol: 'AAPL' }), position({ symbol: 'NHPC.NS', side: 'Sell', broker_id: 'zerodha', pnl: -20 })]);
      await expect(panel(page).getByTestId('position-row')).toHaveCount(2, { timeout: 8000 });
      await row(page, 'AAPL').focus();
      expect(await violations(page)).toEqual([]);
      await page.getByTestId('position-close-zerodha-NHPC.NS').click();
      expect(await violations(page)).toEqual([]);
      await dialog(page).getByLabel('Product').selectOption('MIS');
      await dialog(page).getByTestId('confirm-accept').click();
      await expect(dialog(page)).toContainText('Live trading is not armed.');
      expect(await violations(page)).toEqual([]);
    });
  }

  test('by keyboard: Enter on a row opens the close preview, Escape leaves everything as it was', async ({ page }) => {
    await logCommands(page);
    await withPositions(page, [position({ symbol: 'AAPL' }), position({ symbol: 'MSFT' })]);
    await row(page, 'AAPL').focus();
    await page.keyboard.press('ArrowDown');
    await expect(row(page, 'MSFT')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(dialog(page)).toContainText('Sell 10 MSFT at market');
    await expect(dialog(page).getByTestId('confirm-cancel')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(dialog(page)).toHaveCount(0);
    await expect(row(page, 'MSFT')).toBeFocused();
    expect(await calls(page, 'place_order')).toHaveLength(0);
  });
});
