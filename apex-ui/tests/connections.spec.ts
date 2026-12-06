import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';

/**
 * The Connections screen: where live data comes from, where orders go, and how to change either.
 * Only paper and Zerodha may take orders, and choosing an account never arms or sends anything.
 */

const screen = (page: Page) => page.getByTestId('connections-page');

const api = <T = unknown>(page: Page, fn: string, ...args: unknown[]) =>
  page.evaluate(async ([name, a]) => {
    const path = '/src/lib/tauri.ts';
    const mod = await import(/* @vite-ignore */ path) as Record<string, (...x: unknown[]) => Promise<unknown>>;
    return mod[name as string](...(a as unknown[]));
  }, [fn, args] as const) as Promise<T>;

const mock = (page: Page, name: string, ...args: unknown[]) =>
  page.evaluate(([n, a]) => ((window as unknown as { __apexMock: Record<string, (...x: unknown[]) => unknown> }).__apexMock[n as string])(...(a as unknown[])), [name, args] as const);

type Call = { cmd: string; args?: Record<string, unknown> };
const calls = (page: Page) => page.evaluate(() => (window as unknown as { __ipcLog: Call[] }).__ipcLog);
const commands = async (page: Page) => (await calls(page)).map((c) => c.cmd);

/** Anything that arms live trading, switches something on or sends an order. */
const ACTING = ['set_live_armed', 'preview_order', 'place_order', 'preview_close_position', 'close_position', 'run_strategy_file', 'preview_enable_automation', 'set_automation_enabled', 'modify_order', 'cancel_order', 'kill_switch'];

interface Options { vault?: 'uninitialized' | 'locked' | 'unlocked'; health?: unknown }

async function start(page: Page, { vault = 'unlocked', health }: Options = {}) {
  await page.addInitScript(([status, patch]) => {
    const w = window as unknown as { __mockVaultStart: unknown; __ipcLog: unknown[]; __mockHealthPatch: unknown };
    w.__mockVaultStart = status;
    w.__ipcLog = [];
    if (patch) w.__mockHealthPatch = patch;
  }, [vault, health ?? null] as const);
  await page.goto('/');
  await page.waitForLoadState('networkidle');
  if (vault !== 'unlocked') await page.getByTestId('vault-skip').click();
}

async function openConnections(page: Page, tab: 'data' | 'orders' = 'data') {
  await page.getByTestId('open-connections').click();
  await expect(screen(page)).toBeVisible();
  await page.getByTestId(`connections-tab-${tab}`).click();
}

test.describe('Connections screen', () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test('has its own sidebar entry, takes the place of the workspace and gives it back', async ({ page }) => {
    await start(page);
    await page.getByTestId('order-quantity-input').fill('37');
    await page.getByTestId('open-connections').click();
    await expect(page.getByRole('heading', { level: 1, name: 'Connections' })).toBeFocused();
    await expect(page.getByTestId('open-connections')).toHaveAttribute('aria-current', 'page');
    await expect(page.getByTestId('tab-chart')).not.toHaveAttribute('aria-current', 'page');
    await expect(page.getByTestId('focus-layout')).toBeHidden();

    await page.getByTestId('open-settings').click();
    await expect(screen(page)).toHaveCount(0);
    await expect(page.getByTestId('settings-panel')).toBeVisible();
    await page.getByTestId('open-connections').click();
    await expect(page.getByTestId('settings-panel')).toHaveCount(0);

    await page.getByRole('button', { name: 'Close connections' }).click();
    await expect(screen(page)).toHaveCount(0);
    await expect(page.getByTestId('order-quantity-input')).toHaveValue('37');
  });

  test('says at a glance where data comes from and where orders go', async ({ page }) => {
    await start(page);
    await openConnections(page);
    await expect(page.getByTestId('connections-tab-data')).toContainText('Yahoo Finance (delayed), 7 of 7 symbols');
    await expect(page.getByTestId('connections-tab-orders')).toContainText('Paper Trading, simulated');
  });

  test('says what can be added: signed data plugins under Live data, and nothing for orders', async ({ page }) => {
    await start(page);
    await openConnections(page);
    await expect(screen(page).getByText(/cannot be added from the app/)).toHaveCount(0);
    await expect(screen(page).getByText('Custom data sources are added as signed plugins.', { exact: false })).toHaveCount(1);
    await expect(screen(page).getByRole('button', { name: 'Install from file' })).toHaveCount(1);
    await page.getByTestId('connections-tab-orders').click();
    await expect(screen(page).getByText('Data plugins cannot take orders either.')).toHaveCount(1);
    await expect(screen(page).getByRole('button', { name: /install|add adapter|add plugin/i })).toHaveCount(0);
  });
});

test.describe('Live data', () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test('lists every source with its quality as reported and its state', async ({ page }) => {
    await start(page);
    await openConnections(page);
    const yahoo = page.getByTestId('data-feed-yahoo');
    await expect(yahoo).toContainText('Yahoo Finance');
    await expect(yahoo).toContainText('delayed');
    await expect(yahoo).toContainText('Connected');
    await expect(yahoo).toContainText('Serves 7 of 7 watchlist symbols');
    const zerodha = page.getByTestId('data-feed-zerodha_kite');
    await expect(zerodha).toContainText('live');
    await expect(zerodha).toContainText('Not connected');
    await expect(zerodha).toContainText('Can serve 4 of 7');
    for (const feed of ['angel_one', 'groww', 'robinhood', 'binance', 'coinbase', 'polymarket']) {
      await expect(page.getByTestId(`data-feed-${feed}`)).toBeVisible();
    }
    await expect(page.getByTestId('data-feed-binance')).toContainText('exchange');
    // Paper serves no data, so it is not a source.
    await expect(page.getByTestId('data-feed-paper')).toHaveCount(0);
  });

  test('a degraded source gives the backend reason', async ({ page }) => {
    await start(page, {
      health: { adapters: [{ adapter_id: 'yahoo', adapter_type: 'market_data', status: 'degraded', message: 'Rate limited by Yahoo', last_check: new Date().toISOString() }] },
    });
    await openConnections(page);
    await expect(page.getByTestId('data-feed-yahoo')).toContainText('Degraded');
    await expect(page.getByTestId('data-feed-yahoo')).toContainText('Rate limited by Yahoo');
  });

  test('a source is set up, tested, switched off and removed, and removing asks first', async ({ page }) => {
    await start(page);
    await openConnections(page);
    await page.getByTestId('adapter-expand-binance').click();
    await page.getByTestId('adapter-field-binance-api_key').fill('b-key');
    await page.getByTestId('adapter-field-binance-api_secret').fill('b-secret');
    await page.getByTestId('adapter-save-binance').click();
    await expect(page.getByTestId('adapter-notice-binance')).toContainText('Saved');
    await page.getByTestId('adapter-test-binance').click();
    await expect(page.getByTestId('adapter-test-result-binance')).toContainText('Credentials stored');

    await page.getByTestId('adapter-enabled-binance').click();
    await expect(page.getByTestId('adapter-enabled-binance')).not.toBeChecked();
    await expect(page.getByTestId('data-feed-binance')).toContainText('Turned off');

    await page.getByTestId('adapter-remove-binance').click();
    await expect(page.getByRole('alertdialog')).toContainText('Binance');
    await page.getByTestId('confirm-cancel').click();
    expect(await commands(page)).not.toContain('delete_adapter_config');
    await page.getByTestId('adapter-remove-binance').click();
    await page.getByTestId('confirm-accept').click();
    await expect(page.getByTestId('adapter-notice-binance')).toContainText('removed');
  });

  test('unsaved edits survive the settings being read again in another order', async ({ page }) => {
    await start(page);
    await api(page, 'saveAdapterConfig', { adapter_id: 'zerodha', enabled: true, settings: { redirect_url: 'https://one.example', a_note: 'x' }, secrets: {}, clear_secrets: [] });
    await openConnections(page, 'orders');
    await page.getByTestId('adapter-expand-zerodha').click();
    const field = page.getByTestId('adapter-field-zerodha-redirect_url');
    await expect(field).toHaveValue('https://one.example');
    await field.fill('https://typed.example');
    // Saved in the other order, as the desktop app may send it.
    const reads = (await commands(page)).filter((c) => c === 'get_adapter_configs').length;
    await page.evaluate(async () => {
      const path = '/src/lib/tauri.ts';
      const mod = await import(/* @vite-ignore */ path);
      const config = (await mod.getAdapterConfigs()).find((c: { adapter_id: string }) => c.adapter_id === 'zerodha');
      const entries = Object.entries(config.settings).reverse();
      for (const key of Object.keys(config.settings)) delete config.settings[key];
      Object.assign(config.settings, Object.fromEntries(entries));
    });
    await expect.poll(async () => (await commands(page)).filter((c) => c === 'get_adapter_configs').length, { timeout: 12_000 }).toBeGreaterThan(reads + 1);
    await expect(field).toHaveValue('https://typed.example');
  });

  test('a broker that pastes a session token takes it here', async ({ page }) => {
    await start(page);
    await openConnections(page);
    await page.getByTestId('adapter-expand-angel_one').click();
    await page.getByTestId('broker-token-angel_one').fill('jwt-token');
    await page.getByTestId('broker-connect-angel_one').click();
    await expect(page.getByTestId('broker-card-angel_one')).toContainText(/authenticated/i);
    await expect(page.getByTestId('broker-token-angel_one')).toHaveValue('');
    await page.getByTestId('broker-disconnect-angel_one').click();
    await expect(page.getByTestId('broker-disconnect-angel_one')).toBeDisabled();
  });

  test('the source of one symbol is chosen here and remembered', async ({ page }) => {
    await start(page);
    await openConnections(page);
    const choice = page.getByTestId('symbol-source-TCS.NS');
    await expect(choice).toHaveValue('auto');
    await expect(page.getByTestId('symbol-active-TCS.NS')).toContainText('Yahoo Finance');
    // A source that cannot serve it is listed, says why, and cannot be picked.
    await expect(choice.locator('option[value="zerodha_kite"]')).toHaveText('Zerodha Kite (not connected)');
    await expect(choice.locator('option[value="zerodha_kite"]')).toBeDisabled();
    await expect(page.getByTestId('symbol-source-AAPL').locator('option[value="zerodha_kite"]')).toContainText('does not cover');
    await choice.selectOption('yahoo');
    await expect(choice).toHaveValue('yahoo');
    await page.getByRole('button', { name: 'Close connections' }).click();
    await expect(page.getByTestId('feed-badge-TCS.NS')).toHaveAttribute('title', /pinned/);
    const saved = await page.evaluate(() => JSON.parse(localStorage.getItem('market-storage')!).state.providerPrefs);
    expect(saved).toEqual({ 'TCS.NS': 'yahoo' });
  });

  test('one source is applied to several symbols, and those it cannot serve are named', async ({ page }) => {
    await start(page);
    await api(page, 'setBrokerSession', 'zerodha', 'mock-session');
    await openConnections(page);
    await expect(page.getByTestId('bulk-apply')).toBeDisabled();
    await page.getByTestId('symbol-select-all').check();
    await page.getByTestId('bulk-source').selectOption('zerodha_kite');
    await expect(page.getByTestId('bulk-apply')).toHaveText('Apply to 7');
    await page.getByTestId('bulk-apply').click();
    await expect(page.getByTestId('bulk-result')).toContainText('Zerodha Kite chosen for 4 symbols.');
    await expect(page.getByTestId('bulk-result')).toContainText('Skipped AAPL, MSFT, GOOGL');
    await expect(page.getByTestId('symbol-source-INFY.NS')).toHaveValue('zerodha_kite');
    await expect(page.getByTestId('symbol-source-AAPL')).toHaveValue('auto');
    const pinned = (await calls(page)).filter((c) => c.cmd === 'set_symbol_provider').map((c) => c.args!.symbol);
    expect([...new Set(pinned)].sort()).toEqual(['HDFCBANK.NS', 'INFY.NS', 'RELIANCE.NS', 'TCS.NS']);

    // Back to automatic for two of them.
    await page.getByTestId('symbol-select-all').check();
    await page.getByTestId('symbol-select-all').uncheck();
    await page.getByTestId('symbol-select-TCS.NS').check();
    await page.getByTestId('symbol-select-INFY.NS').check();
    await page.getByTestId('bulk-source').selectOption('auto');
    await page.getByTestId('bulk-apply').click();
    await expect(page.getByTestId('symbol-source-TCS.NS')).toHaveValue('auto');
    await expect(page.getByTestId('symbol-source-RELIANCE.NS')).toHaveValue('zerodha_kite');
  });

  test('a choice the app refuses is said, and nothing is remembered', async ({ page }) => {
    await start(page);
    await openConnections(page);
    await expect(page.getByTestId('symbol-source-TCS.NS')).toBeVisible();
    await page.evaluate(() => { (window as unknown as { __mockFaults: unknown }).__mockFaults = { set_symbol_provider: { error: 'Unknown data feed' } }; });
    await page.getByTestId('symbol-source-TCS.NS').selectOption('yahoo');
    await expect(page.getByTestId('symbol-sources-error')).toContainText('Unknown data feed');
    await expect(page.getByTestId('symbol-source-TCS.NS')).toHaveValue('auto');
    expect(await page.evaluate(() => JSON.parse(localStorage.getItem('market-storage') ?? '{"state":{"providerPrefs":{}}}').state.providerPrefs)).toEqual({});
  });

  test('sources that cannot be read say so and can be read again', async ({ page }) => {
    await page.addInitScript(() => { (window as unknown as { __mockFaults: unknown }).__mockFaults = { get_symbol_feeds: { error: 'feeds unavailable' } }; });
    await start(page);
    await openConnections(page);
    await expect(page.getByTestId('symbol-sources-error')).toContainText('feeds unavailable');
    await expect(page.getByTestId('data-feed-yahoo')).toContainText('Not known');
    await page.evaluate(() => { (window as unknown as { __mockFaults: unknown }).__mockFaults = {}; });
    await page.getByTestId('symbol-sources-retry').click();
    await expect(page.getByTestId('symbol-source-TCS.NS')).toBeVisible();
    await expect(page.getByTestId('data-feed-yahoo')).toContainText('Connected');
  });
});

test.describe('Orders', () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test('only paper and Zerodha can be chosen; the rest say why and offer nothing', async ({ page }) => {
    await start(page);
    await openConnections(page, 'orders');
    const choice = page.getByTestId('active-broker-select');
    await expect(choice).toHaveValue('paper');
    expect(await choice.locator('option').evaluateAll((all) => all.map((o) => (o as HTMLOptionElement).value))).toEqual(['paper', 'zerodha']);
    for (const [id, reason] of [
      ['angel_one', 'Live orders are disabled for Angel One'],
      ['groww', 'Live orders are disabled for Groww'],
      ['robinhood', 'Live orders are disabled for Robinhood'],
      ['binance', 'Live orders are disabled for Binance'],
      ['coinbase', 'Live orders are disabled for Coinbase'],
    ]) {
      const row = page.getByTestId(`orders-blocked-${id}`);
      await expect(row).toContainText(reason);
      await expect(row.locator('button, input, select')).toHaveCount(0);
    }
  });

  test('choosing Zerodha asks first, arms nothing and sends nothing; paper is one step back', async ({ page }) => {
    await start(page);
    await openConnections(page, 'orders');
    const choice = page.getByTestId('active-broker-select');
    await choice.selectOption('zerodha');
    const question = page.getByRole('alertdialog');
    await expect(question).toContainText('Zerodha Kite');
    await expect(question).toContainText('Live trading is not armed');
    await expect(question).toHaveAttribute('data-mode', 'live');
    await expect(page.getByTestId('trading-mode')).toHaveText('Paper');
    await page.keyboard.press('Escape');
    await expect(choice).toHaveValue('paper');
    await expect(choice).toBeFocused();

    await choice.selectOption('zerodha');
    await page.getByTestId('confirm-accept').click();
    await expect(choice).toHaveValue('zerodha');
    await expect(page.getByTestId('trading-mode')).toHaveText('Live · Zerodha Kite');
    await expect(page.getByTestId('live-arm-toggle')).toContainText('Live off');
    await expect(page.getByTestId('connections-tab-orders')).toContainText('Zerodha Kite, live');
    await expect(page.getByTestId('orders-live-account')).toContainText('Live: Zerodha Kite. Not armed.');
    await page.getByRole('button', { name: 'Close connections' }).click();
    await expect(page.getByTestId('order-broker-select')).toHaveValue('zerodha');
    await expect(page.getByTestId('order-entry-panel')).toHaveAttribute('data-mode', 'live');
    await expect(page.getByTestId('order-confirm-dialog')).toHaveCount(0);

    await openConnections(page, 'orders');
    await choice.selectOption('paper');
    await expect(page.getByRole('alertdialog')).toHaveCount(0);
    await expect(page.getByTestId('trading-mode')).toHaveText('Paper');
    expect((await commands(page)).filter((c) => ACTING.includes(c))).toEqual([]);
  });

  test('the question says when live trading is already armed', async ({ page }) => {
    await start(page);
    await page.getByTestId('live-arm-toggle').click();
    await page.getByTestId('confirm-accept').click();
    await expect(page.getByTestId('live-arm-toggle')).toContainText('armed');
    await openConnections(page, 'orders');
    await page.getByTestId('active-broker-select').selectOption('zerodha');
    await expect(page.getByRole('alertdialog')).toContainText('Live trading is armed');
  });

  test('Zerodha cannot be chosen before it is set up', async ({ page }) => {
    await start(page);
    await mock(page, 'setBrokerConnection', 'zerodha', { configured: false, execution_available: false, status: 'not_configured' });
    await openConnections(page, 'orders');
    await expect(page.getByTestId('active-broker-select').locator('option[value="zerodha"]')).toBeDisabled();
    await expect(page.getByTestId('active-broker-select').locator('option[value="zerodha"]')).toContainText('not set up');
    await expect(page.getByTestId('orders-zerodha-state')).toContainText('Not set up');
  });

  test('a broker whose connection refuses live orders cannot be chosen', async ({ page }) => {
    await start(page);
    await mock(page, 'setBrokerConnection', 'zerodha', { live_blocked_reason: 'Live orders are disabled for Zerodha Kite: a test reason.' });
    await openConnections(page, 'orders');
    const option = page.getByTestId('active-broker-select').locator('option[value="zerodha"]');
    await expect(option).toBeDisabled();
    await expect(option).toContainText('cannot take orders');
  });

  test('a broker already on the ticket that cannot take orders is called out', async ({ page }) => {
    await start(page);
    await page.getByTestId('order-broker-select').selectOption('angel_one');
    await openConnections(page, 'orders');
    await expect(page.getByTestId('connections-tab-orders')).toContainText('Angel One cannot take orders');
    await page.getByTestId('active-broker-select').selectOption('paper');
    await expect(page.getByTestId('connections-tab-orders')).toContainText('Paper Trading, simulated');
  });

  test('Zerodha setup and the daily login are here', async ({ page }) => {
    await start(page);
    await openConnections(page, 'orders');
    await expect(page.getByTestId('zerodha-login')).toContainText('Save the API key and secret first');
    await page.getByTestId('adapter-expand-zerodha').click();
    await page.getByTestId('adapter-field-zerodha-api_key').fill('kite-key');
    await page.getByTestId('adapter-field-zerodha-api_secret').fill('kite-secret');
    await page.getByTestId('adapter-save-zerodha').click();
    await expect(page.getByTestId('adapter-notice-zerodha')).toContainText('Saved');
    await page.context().route('https://kite.zerodha.com/**', (route) => route.abort());
    await page.getByTestId('zerodha-open-login').click();
    await expect(page.getByTestId('zerodha-login-url')).toContainText('kite.zerodha.com');
    await page.getByTestId('zerodha-request-token').fill('request-token');
    await page.getByTestId('zerodha-connect').click();
    await expect(page.getByTestId('zerodha-login-notice')).toContainText('Logged in');
    await expect(page.getByTestId('orders-zerodha-state')).toContainText('Logged in');
    await expect(page.getByTestId('active-broker-select')).toHaveValue('paper');
    await page.getByTestId('zerodha-disconnect').click();
    await expect(page.getByTestId('orders-zerodha-state')).toContainText('Needs today');
    expect((await commands(page)).filter((c) => ACTING.includes(c))).toEqual([]);
  });
});

test.describe('The vault', () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test('with no vault, one notice offers to create it and fields explain themselves', async ({ page }) => {
    await start(page, { vault: 'uninitialized' });
    await openConnections(page, 'orders');
    await expect(page.getByTestId('vault-state')).toHaveCount(1);
    await expect(page.getByTestId('vault-bar')).toContainText('No vault yet');
    await expect(page.getByTestId('vault-open-gate')).toHaveText('Create vault');
    await expect(page.locator('[data-testid^="adapter-unlock-"]')).toHaveCount(0);
    await expect(page.getByTestId('active-broker-select').locator('option[value="zerodha"]')).toBeDisabled();
    await expect(page.getByTestId('orders-zerodha-state')).toContainText('Needs the vault');

    await page.getByTestId('connections-tab-data').click();
    await expect(page.getByTestId('data-feed-binance')).toContainText('Needs the vault');
    await page.getByTestId('adapter-expand-binance').click();
    const field = page.getByTestId('adapter-field-binance-api_key');
    await field.click();
    await expect(field).toBeFocused();
    await expect(field).toHaveAttribute('aria-readonly', 'true');
    await expect(field).toHaveAccessibleDescription(/create a vault/i);
    await field.pressSequentially('abc');
    await expect(field).toHaveValue('');
    const toggle = page.getByTestId('adapter-field-binance-testnet');
    await toggle.focus();
    await expect(toggle).toBeFocused();
    await toggle.click({ force: true });
    await expect(toggle).not.toBeChecked();
    await expect(page.getByTestId('adapter-save-binance')).toBeDisabled();

    await page.getByTestId('vault-open-gate').click();
    await page.getByTestId('vault-passphrase-input').fill('a long test phrase');
    await page.getByTestId('vault-confirm-input').fill('a long test phrase');
    await page.getByTestId('vault-submit').click();
    await expect(page.getByTestId('vault-state')).toContainText('unlocked');
    await field.fill('abc');
    await expect(field).toHaveValue('abc');
  });

  test('a vault that cannot be read says so and can be read again', async ({ page }) => {
    await start(page);
    await page.evaluate(() => { (window as unknown as { __mockFaults: unknown }).__mockFaults = { get_adapter_configs: { error: 'no vault file access' } }; });
    await openConnections(page);
    await expect(page.getByTestId('connections-error')).toContainText('no vault file access');
    await page.evaluate(() => { (window as unknown as { __mockFaults: unknown }).__mockFaults = {}; });
    await page.getByTestId('connections-retry').click();
    await expect(page.getByTestId('adapter-card-binance')).toBeVisible();
    await expect(page.getByTestId('connections-error')).toHaveCount(0);
  });
});

test.describe('Ways in', () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test('from the command palette', async ({ page }) => {
    await start(page);
    await page.keyboard.press('Control+k');
    await page.getByTestId('palette-input').fill('zerodha login');
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('connections-tab-orders')).toHaveAttribute('data-state', 'active');
    await page.keyboard.press('Control+k');
    await page.getByTestId('palette-input').fill('live data source');
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('connections-tab-data')).toHaveAttribute('data-state', 'active');
  });

  test('from the Paper or Live chip and from the account name in the command bar', async ({ page }) => {
    await start(page);
    await page.getByTestId('trading-mode').click();
    await expect(page.getByTestId('connections-tab-orders')).toHaveAttribute('data-state', 'active');
    await page.getByRole('button', { name: 'Close connections' }).click();
    await expect(page.getByTestId('trading-mode')).toBeFocused();
    await page.getByTestId('account-chip').click();
    await expect(page.getByTestId('connections-tab-orders')).toHaveAttribute('data-state', 'active');
  });

  test('from both Settings sections', async ({ page }) => {
    await start(page);
    await page.getByTestId('open-settings').click();
    await expect(page.getByTestId('adapter-card-llm:copilot')).toBeVisible();
    await expect(page.getByTestId('adapter-card-zerodha')).toHaveCount(0);
    await page.getByTestId('settings-open-connections').click();
    await expect(page.getByTestId('connections-tab-orders')).toHaveAttribute('data-state', 'active');
    await page.getByTestId('open-settings').click();
    await page.getByTestId('settings-tab-data').click();
    await page.getByTestId('settings-open-connections').click();
    await expect(page.getByTestId('connections-tab-data')).toHaveAttribute('data-state', 'active');
  });

  test('from the watchlist source menu and from the order ticket', async ({ page }) => {
    await start(page);
    await page.getByTestId('feed-badge-TCS.NS').click();
    await page.getByTestId('feed-manage').click();
    await expect(page.getByTestId('connections-tab-data')).toHaveAttribute('data-state', 'active');
    await page.getByRole('button', { name: 'Close connections' }).click();
    await page.getByTestId('order-broker-select').selectOption('zerodha');
    await page.getByTestId('order-open-connections').click();
    await expect(page.getByTestId('connections-tab-orders')).toHaveAttribute('data-state', 'active');
  });
});

/** Linux draws text wider than macOS: a row must not be a tight fit. */
const spare = (page: Page, testId: string) => page.getByTestId(testId).evaluate((el) => {
  const range = document.createRange();
  range.selectNodeContents(el);
  return el.clientWidth - range.getBoundingClientRect().width;
});

async function scan(page: Page, name: string, found: Record<string, string[]>) {
  await page.waitForTimeout(250);
  const result = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa']).exclude('[data-testid="ticker-tape"]').analyze();
  const bad = result.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical')
    .flatMap((v) => v.nodes.map((n) => `${v.id} | ${n.target.join(' ')} | ${n.html.slice(0, 140)}`));
  if (bad.length) found[name] = bad;
}

for (const scheme of ['light', 'dark'] as const) {
  test.describe(`Connections accessibility, ${scheme}`, () => {
    test.use({ viewport: { width: 1280, height: 800 } });

    test('both views, opened forms, the question and a missing vault', async ({ page }) => {
      test.slow();
      await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
      await start(page);
      const found: Record<string, string[]> = {};
      await openConnections(page);
      await expect(page.getByTestId('symbol-source-TCS.NS')).toBeVisible();
      await scan(page, 'live data', found);
      await page.getByTestId('adapter-expand-binance').click();
      await page.getByTestId('adapter-expand-angel_one').click();
      await scan(page, 'opened sources', found);
      await page.getByTestId('connections-tab-orders').click();
      await page.getByTestId('adapter-expand-zerodha').click();
      await page.getByTestId('session-tokens-details').locator('summary').click();
      await scan(page, 'orders', found);
      await page.getByTestId('active-broker-select').selectOption('zerodha');
      await scan(page, 'question', found);
      await page.getByTestId('confirm-accept').click();
      await scan(page, 'live account', found);
      await page.getByTestId('vault-lock').click();
      await page.getByTestId('vault-skip').click();
      await scan(page, 'locked', found);
      expect(found).toEqual({});
    });

    test('first run with no vault', async ({ page }) => {
      await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
      await start(page, { vault: 'uninitialized' });
      const found: Record<string, string[]> = {};
      await openConnections(page, 'orders');
      await page.getByTestId('adapter-expand-zerodha').click();
      await scan(page, 'orders, no vault', found);
      await page.getByTestId('connections-tab-data').click();
      await scan(page, 'data, no vault', found);
      expect(found).toEqual({});
    });
  });
}

for (const sidebar of ['collapsed', 'expanded'] as const) {
  test.describe(`Connections in the smallest window, sidebar ${sidebar}`, () => {
    test.use({ viewport: { width: 1024, height: 700 } });

    test('fits without sideways scrolling, with room to spare', async ({ page }) => {
      await page.addInitScript((side) => localStorage.setItem('apex.sidebar.collapsed', String(side === 'collapsed')), sidebar);
      await start(page, { vault: 'uninitialized' });
      await openConnections(page);
      await expect(page.getByTestId('symbol-source-TCS.NS')).toBeVisible();
      await page.getByTestId('adapter-expand-binance').click();
      for (const tab of ['data', 'orders'] as const) {
        await page.getByTestId(`connections-tab-${tab}`).click();
        const overflow = await page.getByTestId('connections-scroll').evaluate((el) => el.scrollWidth - el.clientWidth);
        expect(overflow).toBeLessThanOrEqual(0);
        expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
        expect(await spare(page, `connections-answer-${tab}`)).toBeGreaterThanOrEqual(30);
      }
      await page.getByTestId('connections-tab-data').click();
      // The table keeps a margin: its columns could grow by this much and still fit.
      const room = await page.getByTestId('symbol-table').evaluate((table) => {
        const probe = table.cloneNode(true) as HTMLTableElement;
        probe.style.width = 'max-content';
        probe.style.position = 'absolute';
        probe.style.visibility = 'hidden';
        table.parentElement!.append(probe);
        const wanted = probe.getBoundingClientRect().width;
        probe.remove();
        return table.parentElement!.clientWidth - wanted;
      });
      expect(room).toBeGreaterThanOrEqual(30);
    });
  });
}
