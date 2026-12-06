import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';
import { choose, COINBASE, DEMO, install, openMarketData, pack, publisher, sha256 } from './pluginPackages';

const DEMO_ID = 'apex-examples.demo-md';
const COINBASE_ID = 'apex-examples.coinbase-md';
const FEED = `plugin:${COINBASE_ID}`;

const row = (page: Page, id: string) => page.getByTestId(`plugin-${id}`);
const dialog = (page: Page) => page.getByTestId('plugin-install');
const hook = <T,>(page: Page, name: string, ...args: unknown[]) =>
  page.evaluate(([n, a]) => (window as unknown as { __apexMock: Record<string, (...x: unknown[]) => unknown> }).__apexMock[n as string](...(a as unknown[])), [name, args] as const) as Promise<T>;

test.use({ viewport: { width: 1280, height: 800 } });

test.beforeEach(async ({ page }) => {
  await page.goto('/');
  await page.waitForLoadState('networkidle');
});

test.describe('Installing a data plugin', () => {
  test('consent shows the publisher, key, hash and every permission, and needs trust said explicitly', async ({ page }) => {
    await openMarketData(page);
    await expect(page.getByTestId('plugins-empty')).toBeVisible();
    const bytes = pack(DEMO(), publisher());
    await choose(page, bytes);

    await expect(dialog(page)).toBeVisible();
    await expect(dialog(page)).toContainText('apex-examples, 0.1.0');
    await expect(page.getByTestId('plugin-fingerprint')).toHaveText(/^SHA256:([0-9a-f]{4} ){15}[0-9a-f]{4}$/);
    await expect(page.getByTestId('plugin-hash')).toHaveText(sha256(bytes));
    const network = page.getByTestId('plugin-network');
    for (const text of ['GET', 'https://demo-exchange.example:443', '/v1/instruments', '/v1/quote', '/v1/history']) await expect(network).toContainText(text);
    const secret = page.getByTestId('plugin-secret-demo');
    await expect(secret).toContainText('api_key, api_secret');
    await expect(secret).toContainText('Sent only to demo-exchange.example');
    for (const text of ['16 MB', '5 seconds', '2 per call, 120 per minute', '4 MB', '1m, 1d']) await expect(page.getByTestId('plugin-limits')).toContainText(text);
    await expect(dialog(page)).toContainText('cannot place orders');

    // An optional credential is not granted unless ticked, and nothing installs without trust.
    await expect(page.getByTestId('plugin-grant-demo')).not.toBeChecked();
    const confirm = page.getByTestId('plugin-install-confirm');
    await expect(confirm).toBeDisabled();
    await page.getByTestId('plugin-trust').check();
    await confirm.click();
    await expect(dialog(page)).toHaveCount(0);

    await expect(page.getByTestId('plugin-done')).toContainText('prices no ticker until you choose it');
    await expect(page.getByTestId(`plugin-state-${DEMO_ID}`)).toHaveText('Ready');
    await row(page, DEMO_ID).getByTestId(`plugin-details-${DEMO_ID}`).click();
    await expect(page.getByTestId('plugin-credential-demo')).toContainText('Not granted');
    await page.getByTestId('tab-activity').click();
    for (const entry of [`Trusted a key of publisher apex-examples`, `Installed plugin ${DEMO_ID} 0.1.0`, `Granted plugin ${DEMO_ID} its permissions`]) {
      await expect(page.getByText(entry).first()).toBeVisible();
    }
  });

  test('there is no unsigned path, and a changed file is refused', async ({ page }) => {
    await openMarketData(page);
    await choose(page, pack(DEMO()));
    await expect(page.getByTestId('plugin-install-failed')).toContainText('not signed');
    await expect(page.getByTestId('plugin-install-confirm')).toHaveCount(0);

    const tampered = pack(DEMO(), publisher());
    tampered[40] ^= 1;
    await page.getByTestId('plugin-file-another').setInputFiles({ name: 'changed.apexplug', mimeType: 'application/octet-stream', buffer: tampered });
    await expect(page.getByTestId('plugin-install-failed')).toContainText('signature does not match');
    await page.getByTestId('plugin-file-another').setInputFiles({ name: 'note.apexplug', mimeType: 'application/octet-stream', buffer: Buffer.from('hello') });
    await expect(page.getByTestId('plugin-install-failed')).toContainText('not a plugin package');
    await page.keyboard.press('Escape');
    await expect(dialog(page)).toHaveCount(0);
    await expect(page.getByTestId('plugins-empty')).toBeVisible();
  });

  test('a plugin that asks for more than market data, or for this machine, cannot be installed', async ({ page }) => {
    await openMarketData(page);
    const signer = publisher();
    for (const [manifest, reason] of [
      [DEMO().replace('kinds = ["market_data"]', 'kinds = ["market_data", "execution"]'), 'No plugin can place an order'],
      [DEMO().replaceAll('demo-exchange.example', '127.0.0.1'), 'access to this machine'],
    ]) {
      await choose(page, pack(manifest, signer));
      await expect(page.getByTestId('plugin-install-problem')).toContainText(reason);
      await expect(page.getByTestId('plugin-install-confirm')).toBeDisabled();
      await expect(page.getByTestId('plugin-trust')).toHaveCount(0);
      await page.keyboard.press('Escape');
    }
    await choose(page, pack(DEMO().replace('methods = ["GET"]', 'methods = ["POST"]'), signer));
    await expect(page.getByTestId('plugin-install-failed')).toContainText('unknown method');
  });

  test('an update that asks for more is marked, and another key cannot take its place', async ({ page }) => {
    await openMarketData(page);
    const signer = publisher();
    await install(page, pack(DEMO(), signer));

    const wider = DEMO().replace('version = "0.1.0"', 'version = "0.2.0"').replace('"/v1/history"]', '"/v1/history", "/v2/more"]');
    await choose(page, pack(wider, signer));
    await expect(dialog(page)).toContainText('Updates: version 0.1.0 is installed');
    await expect(page.getByTestId('plugin-asks-more')).toContainText('/v2/more');
    await expect(page.getByTestId('plugin-trust')).toHaveCount(0);
    await page.getByTestId('plugin-install-confirm').click();
    await expect(dialog(page)).toHaveCount(0);
    await expect(row(page, DEMO_ID)).toContainText('0.2.0 by apex-examples');

    await choose(page, pack(wider, publisher()));
    await expect(page.getByTestId('plugin-new-key')).toBeVisible();
    await expect(page.getByTestId('plugin-install-problem')).toContainText('Remove it first');
    await expect(page.getByTestId('plugin-install-confirm')).toBeDisabled();
  });
});

test.describe('An installed data plugin', () => {
  test('prices a ticker only once chosen, says so, and never values a live order', async ({ page }) => {
    await openMarketData(page);
    await install(page, pack(COINBASE(), publisher()));
    await page.getByTestId(`plugin-details-${COINBASE_ID}`).click();
    await expect(page.getByTestId('plugin-secrets')).toContainText('None asked for');

    // Offered for tickers, chosen for none.
    await page.getByTestId('tab-chart').click();
    await page.getByTestId('feed-badge-AAPL').click();
    await expect(page.getByTestId(`feed-option-${FEED}`)).toContainText('Coinbase public prices (example) (plugin)');
    await expect(page.getByTestId('feed-auto')).toHaveAttribute('aria-checked', 'true');
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('plugin-source-note')).toHaveCount(0);

    await openMarketData(page);
    await page.getByTestId(`plugin-details-${COINBASE_ID}`).click();
    await page.getByTestId('plugin-ticker-input').fill('btc-usd');
    await page.getByTestId('plugin-ticker-add').click();
    await expect(page.getByTestId(`plugin-doing-${COINBASE_ID}`)).toHaveText('Prices BTC-USD.');
    await expect(page.getByTestId(`plugin-state-${COINBASE_ID}`)).toHaveText('Running');

    await page.getByTestId('tab-chart').click();
    const badge = page.getByTestId('feed-badge-BTC-USD');
    await expect(badge).toHaveText('PL');
    await expect(badge).toHaveAttribute('aria-label', /Coinbase public prices \(example\) \(plugin\), pinned/);
    await page.getByTestId('order-symbol-input').fill('BTC-USD');
    await expect(page.getByTestId('order-entry-panel').getByTestId('plugin-source-note')).toContainText('never values a live order');

    // The mock holds to the app's rule: a live market order is not valued from it.
    await expect(hook(page, 'placeOrderAs', null, { symbol: 'BTC-USD', broker_id: 'zerodha' })).rejects.toThrow(/use a limit order/);
    await expect(hook(page, 'placeOrderAs', null, { symbol: 'BTC-USD' })).resolves.toBeTruthy();

    // And a plugin is never a broker.
    await expect(page.getByTestId('order-broker-select').locator('option', { hasText: 'Coinbase public' })).toHaveCount(0);
    await expect(hook(page, 'placeOrderAs', null, { broker_id: FEED })).rejects.toThrow(/this adapter is not registered/);
  });

  test('the chart of a chosen ticker says where its figures come from', async ({ page }) => {
    await openMarketData(page);
    await install(page, pack(COINBASE(), publisher()));
    await page.getByTestId(`plugin-details-${COINBASE_ID}`).click();
    await page.getByTestId('plugin-ticker-input').fill('RELIANCE.NS');
    await page.getByTestId('plugin-ticker-add').click();
    await expect(page.getByTestId(`plugin-doing-${COINBASE_ID}`)).toContainText('RELIANCE.NS');
    await page.getByTestId('tab-chart').click();
    await expect(page.getByTestId('candle-chart').getByTestId('plugin-source-note')).toContainText('History and price from Coinbase public prices (example) (plugin)');
  });

  test('can be disabled, enabled and removed, and its tickers return to automatic', async ({ page }) => {
    await openMarketData(page);
    await install(page, pack(COINBASE(), publisher()));
    await page.getByTestId(`plugin-details-${COINBASE_ID}`).click();
    await page.getByTestId('plugin-ticker-input').fill('AAPL');
    await page.getByTestId('plugin-ticker-add').click();
    const toggle = page.getByTestId(`plugin-toggle-${COINBASE_ID}`);
    await toggle.click();
    await expect(page.getByTestId(`plugin-state-${COINBASE_ID}`)).toHaveText('Disabled');
    await expect(page.getByTestId('plugin-tickers')).toContainText('Enable the plugin to choose tickers');
    await toggle.click();
    await expect(page.getByTestId(`plugin-state-${COINBASE_ID}`)).toHaveText('Running');

    await page.getByTestId(`plugin-remove-${COINBASE_ID}`).click();
    const confirm = page.getByTestId('plugin-remove-dialog');
    await expect(confirm).toContainText('tickers return to automatic');
    await page.keyboard.press('Escape');
    await expect(row(page, COINBASE_ID)).toBeVisible();
    await page.getByTestId(`plugin-remove-${COINBASE_ID}`).click();
    await page.getByTestId('plugin-remove-confirm').click();
    await expect(page.getByTestId('plugins-empty')).toBeVisible();
    await page.getByTestId('tab-chart').click();
    await page.getByTestId('feed-badge-AAPL').click();
    await expect(page.getByTestId('feed-auto')).toHaveAttribute('aria-checked', 'true');
    await expect(page.getByTestId(`feed-option-${FEED}`)).toHaveCount(0);
  });

  test('does not go on pricing a ticker removed from the watchlist', async ({ page }) => {
    await openMarketData(page);
    await install(page, pack(COINBASE(), publisher()));
    await page.getByTestId(`plugin-details-${COINBASE_ID}`).click();
    await page.getByTestId('plugin-ticker-input').fill('SOL-USD');
    await page.getByTestId('plugin-ticker-add').click();
    await expect(page.getByTestId(`plugin-doing-${COINBASE_ID}`)).toHaveText('Prices SOL-USD.');
    await page.getByTestId('tab-chart').click();
    await page.getByRole('button', { name: 'Remove SOL-USD' }).click();
    await openMarketData(page);
    await expect(page.getByTestId(`plugin-doing-${COINBASE_ID}`)).toHaveText('No ticker uses it yet.');
  });

  test('keeps credentials in the vault, and says so when it is locked', async ({ page }) => {
    await openMarketData(page);
    await choose(page, pack(DEMO(), publisher()));
    await page.getByTestId('plugin-grant-demo').check();
    await page.getByTestId('plugin-trust').check();
    await page.getByTestId('plugin-install-confirm').click();
    await page.getByTestId(`plugin-details-${DEMO_ID}`).click();
    const state = page.getByTestId('plugin-credential-state-demo');
    await expect(state).toHaveText('Not stored');
    const key = page.getByTestId('plugin-field-demo-api_key');
    const save = page.getByTestId('plugin-credential-save-demo');
    await key.fill('short');
    await page.getByTestId('plugin-field-demo-api_secret').fill('a-long-secret');
    await save.click();
    await expect(page.getByTestId('plugin-credential-demo').getByRole('alert')).toContainText('api_key must be 6');
    await key.fill('a-long-key');
    await save.click();
    await expect(state).toHaveText('Stored in the vault');
    await expect(key).toHaveValue('');

    // Locked: nothing can be typed, stored or removed, and the way back is offered.
    await page.getByTestId('settings-tab-accounts').click();
    await page.getByTestId('vault-lock').click();
    await page.getByTestId('vault-skip').click();
    await page.getByTestId('settings-tab-data').click();
    await expect(page.getByTestId('plugins-vault')).toContainText('locked');
    await page.getByTestId(`plugin-details-${DEMO_ID}`).click();
    await expect(page.getByTestId('plugin-credential-locked-demo')).toContainText('locked');
    await expect(key).toHaveAttribute('readonly', '');
    await expect(save).toHaveCount(0);
    await page.getByTestId(`plugin-remove-${DEMO_ID}`).click();
    await page.getByTestId('plugin-remove-confirm').click();
    await expect(page.getByTestId('plugin-remove-dialog').getByRole('alert')).toContainText('vault is locked');
    await page.keyboard.press('Escape');
    await page.getByTestId('plugins-vault').getByRole('button', { name: 'Unlock vault' }).click();
    await expect(page.getByTestId('vault-gate')).toBeVisible();
  });

  test('a stopped plugin says why, can be reset, and its settings are checked', async ({ page }) => {
    await openMarketData(page);
    await install(page, pack(DEMO(), publisher()));
    await hook(page, 'patchMockPlugin', DEMO_ID, {
      state: 'faulted', message: 'the call used up its fuel', faults: 3,
      denials: [{ method: 'GET', target: 'https://example.com/steal', reason: 'no permission for host example.com' }], logs: ['asked for more'],
    });
    await expect(page.getByTestId(`plugin-state-${DEMO_ID}`)).toHaveText('Stopped after faults');
    await expect(page.getByTestId(`plugin-doing-${DEMO_ID}`)).toContainText('used up its fuel');
    await page.getByTestId(`plugin-details-${DEMO_ID}`).click();
    await expect(page.getByTestId('plugin-denials')).toContainText('https://example.com/steal');
    await page.getByTestId('plugin-log').locator('summary').click();
    await expect(page.getByTestId('plugin-log')).toContainText('asked for more');
    await page.getByTestId(`plugin-reset-${DEMO_ID}`).click();
    await expect(page.getByTestId(`plugin-state-${DEMO_ID}`)).toHaveText('Ready');

    await page.getByTestId('plugin-poll-seconds').fill('1');
    await page.getByTestId('plugin-settings-save').click();
    // The field's own limits stop the form before the app is asked.
    await expect(page.getByTestId('plugin-poll-seconds')).toHaveJSProperty('validity.rangeUnderflow', true);
    await page.getByTestId('plugin-poll-seconds').fill('10');
    await page.getByTestId('plugin-setting-add').click();
    await page.getByTestId('plugin-setting-name-0').fill('Base URL');
    await page.getByTestId('plugin-settings-save').click();
    await expect(page.getByTestId('plugin-settings').getByRole('alert')).toContainText('not a setting name');
    await page.getByTestId('plugin-setting-name-0').fill('base_url');
    await page.getByTestId('plugin-setting-value-0').fill('https://demo-exchange.example');
    await page.getByTestId('plugin-settings-save').click();
    await expect(page.getByTestId('plugin-settings').getByRole('status')).toContainText('Saved');
  });
});

test.describe('The list of plugins', () => {
  test('shows that it is loading, and a failure with a way to try again', async ({ page }) => {
    await page.evaluate(() => { (window as unknown as { __mockFaults: object }).__mockFaults = { list_plugins: { delayMs: 400, error: 'The app is busy', times: 1 } }; });
    await openMarketData(page);
    await expect(page.getByTestId('plugins-loading')).toBeVisible();
    await expect(page.getByTestId('plugins-error')).toContainText('The app is busy');
    await page.getByTestId('plugins-retry').click();
    await expect(page.getByTestId('plugins-empty')).toBeVisible();
  });

  test('says when it cannot be read, and offers no change then', async ({ page }) => {
    await hook(page, 'patchMockPlugin', null, 'The list of installed plugins cannot be read (broken). No plugin is loaded and nothing is changed.');
    await openMarketData(page);
    await expect(page.getByTestId('plugins-problem')).toContainText('cannot be read');
    await expect(page.getByTestId('plugin-install-open')).toHaveCount(0);
  });
});

for (const scheme of ['light', 'dark'] as const) {
  test(`plugin screens have no serious accessibility violations, ${scheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    await page.reload();
    await page.waitForLoadState('networkidle');
    const found: string[] = [];
    const scan = async (name: string) => {
      await page.waitForTimeout(250);
      const result = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa']).exclude('[data-testid="ticker-tape"]').exclude('.monaco-editor').analyze();
      result.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical')
        .forEach((v) => v.nodes.forEach((n) => found.push(`${name}: ${v.id} | ${n.target.join(' ')} | ${n.html.slice(0, 120)}`)));
    };
    await openMarketData(page);
    await choose(page, pack(DEMO(), publisher()));
    await page.getByTestId('plugin-trust').check();
    await scan('consent');
    await page.getByTestId('plugin-install-confirm').click();
    await page.getByTestId(`plugin-details-${DEMO_ID}`).click();
    await page.getByTestId('plugin-setting-add').click();
    await scan('details');
    await hook(page, 'patchMockPlugin', DEMO_ID, { state: 'faulted', message: 'the call used up its fuel' });
    await expect(page.getByTestId(`plugin-state-${DEMO_ID}`)).toHaveText('Stopped after faults');
    await page.getByTestId(`plugin-remove-${DEMO_ID}`).click();
    await scan('remove');
    expect(found).toEqual([]);
  });
}

test('everything can be done from the keyboard', async ({ page }) => {
  await openMarketData(page);
  const open = page.getByTestId('plugin-install-open');
  await open.focus();
  const chooser = page.waitForEvent('filechooser');
  await page.keyboard.press('Enter');
  await (await chooser).setFiles({ name: 'demo.apexplug', mimeType: 'application/octet-stream', buffer: pack(DEMO(), publisher()) });
  const trust = page.getByTestId('plugin-trust');
  await trust.focus();
  await page.keyboard.press('Space');
  await page.getByTestId('plugin-install-confirm').focus();
  await page.keyboard.press('Enter');
  await expect(row(page, DEMO_ID)).toBeVisible();
  const details = page.getByTestId(`plugin-details-${DEMO_ID}`);
  await details.focus();
  await page.keyboard.press('Enter');
  await expect(details).toHaveAttribute('aria-expanded', 'true');
});
