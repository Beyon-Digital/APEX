import { expect, test, type Page } from '@playwright/test';
import { arm, calls, connectZerodha, fault, faultAtStart, logCommands, mock, open, violations } from './tradeHelpers';

test.use({ viewport: { width: 1440, height: 900 } });

const ticket = (page: Page) => page.getByTestId('order-entry-panel');
const submit = (page: Page) => page.getByTestId('order-submit-button');
const dialog = (page: Page) => page.getByTestId('order-confirm-dialog');
const options = (page: Page, testId: string) => page.getByTestId(testId).locator('option').allTextContents();

/** Change what the mock says an adapter can do, before the app asks. */
const capabilities = (page: Page, patch: Record<string, unknown>) => page.addInitScript((next) => {
  (window as unknown as { __mockCapabilityPatch: unknown }).__mockCapabilityPatch = next;
}, patch);

async function fill(page: Page, symbol = 'RELIANCE.NS', quantity = '1') {
  await page.getByTestId('order-symbol-input').fill(symbol);
  await page.getByTestId('order-quantity-input').fill(quantity);
}

test.describe('What the ticket offers', () => {
  test('order types, time in force and extra fields come from the broker', async ({ page }) => {
    await open(page);
    expect(await options(page, 'order-type-select')).toEqual(['Market', 'Limit', 'Stop', 'Stop limit']);
    await expect(page.getByTestId('order-product-select')).toHaveCount(0);
    await expect(page.getByTestId('order-time-in-force')).toHaveCount(0);
    await page.getByTestId('order-broker-select').selectOption('zerodha');
    await expect(page.getByTestId('order-time-in-force')).toHaveText('Day');
    expect(await options(page, 'order-product-select')).toEqual(['CNC (delivery)', 'MIS (intraday)', 'NRML (F&O carry)']);
  });

  test('follows the capabilities, not the broker id', async ({ page }) => {
    await logCommands(page);
    await capabilities(page, {
      zerodha: { execution: { order_types: ['market', 'limit', 'trailing_stop'], order_fields: [
        { key: 'product', label: 'Margin product', options: [{ value: 'MIS', label: 'Intraday' }, { value: 'NRML', label: 'Carry' }] },
      ] } },
    });
    await open(page);
    await connectZerodha(page);
    await arm(page);
    await page.getByTestId('order-type-select').selectOption('STOP_LIMIT');
    await page.getByTestId('order-broker-select').selectOption('zerodha');
    // The type the new broker lacks is dropped, and one the ticket cannot fill in is not offered.
    await expect(page.getByTestId('order-type-select')).toHaveValue('MARKET');
    expect(await options(page, 'order-type-select')).toEqual(['Market', 'Limit']);
    await expect(ticket(page).getByLabel('Margin product')).toHaveValue('MIS');
    await ticket(page).getByLabel('Margin product').selectOption('NRML');
    await fill(page);
    await submit(page).click();
    await expect(dialog(page)).toContainText('Carry');
    expect((await calls<{ request: Record<string, unknown> }>(page, 'preview_order')).at(-1)!.request.product).toBe('NRML');
  });

  test('says it is loading what the brokers accept, and sends nothing until it knows', async ({ page }) => {
    await faultAtStart(page, 'list_adapter_capabilities', { delayMs: 2500 });
    await page.goto('/');
    await expect(page.getByTestId('order-options-loading')).toBeVisible();
    await fill(page);
    await expect(submit(page)).toBeDisabled();
    await expect(submit(page)).toBeEnabled({ timeout: 8000 });
  });

  test('a failed read of the capabilities says why and can be tried again', async ({ page }) => {
    await faultAtStart(page, 'list_adapter_capabilities', { error: 'registry unavailable' });
    await open(page);
    await fill(page);
    await expect(ticket(page).getByRole('alert')).toContainText('registry unavailable');
    await expect(submit(page)).toBeDisabled();
    await fault(page, 'list_adapter_capabilities', null);
    await ticket(page).getByRole('button', { name: 'Try again' }).click();
    await expect(submit(page)).toBeEnabled();
  });

  test('shows why a broker takes no live orders', async ({ page }) => {
    await logCommands(page);
    await capabilities(page, { zerodha: { live_order_entry: { allowed: false, blocked_reason: 'Live orders are disabled for this test.' } } });
    await open(page);
    await page.getByTestId('order-broker-select').selectOption('zerodha');
    await fill(page);
    await expect(page.getByTestId('order-broker-blocked')).toHaveText('Live orders are disabled for this test.');
    await expect(submit(page)).toBeDisabled();
    await page.getByTestId('order-quantity-input').press('Enter');
    expect(await calls(page, 'preview_order')).toHaveLength(0);
  });

  test('an account the registry does not list takes no orders', async ({ page }) => {
    await capabilities(page, { zerodha: null });
    await open(page);
    await page.getByTestId('order-broker-select').selectOption('zerodha');
    await fill(page);
    await expect(page.getByTestId('order-broker-blocked')).toContainText('not registered');
    await expect(submit(page)).toBeDisabled();
  });
});

test.describe('Preview before sending', () => {
  test('a paper order is shown first and sent only when confirmed', async ({ page }) => {
    await logCommands(page);
    await open(page);
    await expect(ticket(page)).toHaveAttribute('data-mode', 'paper');
    await expect(page.getByTestId('order-mode')).toContainText('Paper');
    await fill(page, 'RELIANCE.NS', '10');
    await submit(page).click();
    await expect(dialog(page)).toHaveAttribute('data-mode', 'paper');
    await expect(dialog(page)).toContainText('Buy 10 RELIANCE.NS');
    await expect(dialog(page)).toContainText('1,502.00 INR');
    await expect(dialog(page)).toContainText('Simulated');
    await expect(page.getByTestId('order-confirm-cancel')).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(dialog(page)).toHaveCount(0);
    expect(await calls(page, 'place_order')).toHaveLength(0);
    await expect(page.getByTestId('order-quantity-input')).toHaveValue('10');

    await submit(page).click();
    await page.getByTestId('order-confirm-submit').click();
    await expect(page.getByTestId('order-confirmation')).toContainText('Submitted to Paper Trading');
    await expect(page.getByTestId('order-quantity-input')).toHaveValue('');
    const previewed = await calls<{ request: unknown }>(page, 'preview_order');
    const placed = await calls<{ request: unknown; confirmationId: unknown }>(page, 'place_order');
    expect(placed).toHaveLength(1);
    expect(placed[0].request).toEqual(previewed.at(-1)!.request);
    expect(placed[0].confirmationId).toBeNull();
  });

  test('pressing Enter twice never sends', async ({ page }) => {
    await logCommands(page);
    await open(page);
    await fill(page);
    await page.getByTestId('order-quantity-input').press('Enter');
    await expect(dialog(page)).toBeVisible();
    await expect(page.getByTestId('order-confirm-cancel')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(dialog(page)).toHaveCount(0);
    expect(await calls(page, 'place_order')).toHaveLength(0);
  });

  test('an order can be placed from the keyboard alone', async ({ page }) => {
    await open(page);
    await page.getByTestId('order-broker-select').focus();
    await page.keyboard.press('Tab');
    await expect(page.getByTestId('order-side-buy')).toBeFocused();
    await page.keyboard.press('Tab');
    await page.keyboard.press('Space');
    await expect(page.getByTestId('order-side-sell')).toHaveAttribute('aria-pressed', 'true');
    await page.keyboard.press('Tab');
    await expect(page.getByTestId('order-type-select')).toBeFocused();
    await page.keyboard.press('Tab');
    await expect(page.getByTestId('order-symbol-input')).toBeFocused();
    await page.keyboard.press('Tab');
    await expect(page.getByTestId('order-quantity-input')).toBeFocused();
    await page.keyboard.type('3');
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('order-confirm-cancel')).toBeFocused();
    await page.keyboard.press('Tab');
    await expect(page.getByTestId('order-confirm-submit')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('order-confirmation')).toContainText('Submitted');
  });

  test('a double click on Preview again never also sends', async ({ page }) => {
    await logCommands(page);
    await open(page);
    await fill(page);
    await fault(page, 'place_order', { error: 'not now', times: 1 });
    await submit(page).click();
    await page.getByTestId('order-confirm-submit').click();
    await expect(page.getByTestId('order-confirm-submit')).toHaveText('Preview again');
    await page.getByTestId('order-confirm-submit').dblclick();
    await expect(page.getByTestId('order-confirm-submit')).toHaveText('Place paper order');
    expect(await calls(page, 'place_order')).toHaveLength(1);
  });

  for (const scheme of ['light', 'dark'] as const) {
    test(`the ticket and its preview pass the accessibility checks, paper and live, in ${scheme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
      await open(page);
      await fill(page);
      await page.getByTestId('order-type-select').selectOption('STOP_LIMIT');
      expect(await violations(page)).toEqual([]);
      await connectZerodha(page);
      await page.getByTestId('order-broker-select').selectOption('zerodha');
      expect(await violations(page)).toEqual([]);
      await arm(page);
      await page.getByTestId('order-quantity-input').fill('1');
      await page.getByTestId('order-stop-price-input').fill('1');
      await page.getByTestId('order-price-input').fill('2');
      await submit(page).click();
      await expect(dialog(page)).toBeVisible();
      expect(await violations(page)).toEqual([]);
      await page.keyboard.press('Escape');
      await page.getByTestId('order-broker-select').selectOption('angel_one');
      await expect(page.getByTestId('order-broker-blocked')).toBeVisible();
      await expect(page.getByTestId('order-arm-live')).toHaveCount(0);
      expect(await violations(page)).toEqual([]);
    });
  }

  test('a failed preview says why and can be tried again', async ({ page }) => {
    await open(page);
    await fill(page);
    await fault(page, 'preview_order', { error: 'no quote service', times: 1 });
    await submit(page).click();
    await expect(page.getByTestId('order-error-message')).toContainText('no quote service');
    await page.getByTestId('order-error-message').getByRole('button', { name: 'Try again' }).click();
    await expect(dialog(page)).toBeVisible();
  });

  test('a refused order says why', async ({ page }) => {
    await open(page);
    await fill(page);
    await fault(page, 'place_order', { error: 'Risk check failed: halted', times: 1 });
    await submit(page).click();
    await page.getByTestId('order-confirm-submit').click();
    await expect(dialog(page).getByRole('alert')).toContainText('Risk check failed: halted');
    await expect(page.getByTestId('order-confirm-submit')).toHaveText('Preview again');
    await page.getByTestId('order-confirm-cancel').click();
    await expect(page.getByTestId('order-quantity-input')).toHaveValue('1');
  });
});

test.describe('Live orders', () => {
  async function liveTicket(page: Page) {
    await open(page);
    await connectZerodha(page);
    await page.getByTestId('order-broker-select').selectOption('zerodha');
    await fill(page);
  }

  test('look unlike paper from the ticket to the last button', async ({ page }) => {
    await liveTicket(page);
    await expect(ticket(page)).toHaveAttribute('data-mode', 'live');
    await expect(page.getByTestId('order-mode')).toContainText('Live: Zerodha Kite');
    expect(await ticket(page).evaluate((el) => getComputedStyle(el).borderTopWidth)).toBe('2px');
    await expect(submit(page)).toHaveText('Buy RELIANCE.NS live…');
    await arm(page);
    await submit(page).click();
    await expect(dialog(page)).toHaveAttribute('data-mode', 'live');
    await expect(dialog(page).getByRole('heading')).toHaveText('Confirm live order');
    await expect(dialog(page)).toContainText('real market');
    await expect(dialog(page)).toContainText(/Confirmation expires in \d+s/);
    await expect(page.getByTestId('order-confirm-submit')).toHaveText('Send live order');
    await expect(page.getByTestId('order-confirm-cancel')).toBeFocused();
  });

  test('disarming while the preview is open voids it', async ({ page }) => {
    await logCommands(page);
    await liveTicket(page);
    await arm(page);
    await submit(page).click();
    await expect(page.getByTestId('order-confirm-submit')).toHaveText('Send live order');
    await mock(page, 'disarm');
    await expect(page.getByTestId('order-confirm-submit')).toHaveText('Preview again', { timeout: 8000 });
    await expect(dialog(page)).toContainText('Live trading was disarmed');
    await page.getByTestId('order-confirm-submit').click();
    await expect(dialog(page)).toContainText('Live trading is not armed.');
    expect(await calls(page, 'place_order')).toHaveLength(0);
    await dialog(page).getByTestId('preview-arm').click();
    await page.getByRole('alertdialog').filter({ hasText: 'Arm live trading?' }).getByTestId('confirm-accept').click();
    await page.getByTestId('order-confirm-submit').click(); // Preview again
    await page.getByTestId('order-confirm-submit').click(); // Send
    await expect(page.getByTestId('order-confirmation')).toContainText('Submitted');
    expect(await calls(page, 'place_order')).toHaveLength(1);
  });

  test('an expired confirmation cannot be sent', async ({ page }) => {
    await liveTicket(page);
    await arm(page);
    await mock(page, 'setMockConfirmationTtl', 2);
    await submit(page).click();
    await expect(dialog(page)).toContainText('The confirmation expired', { timeout: 6000 });
    await expect(page.getByTestId('order-confirm-submit')).toHaveText('Preview again');
  });
});
