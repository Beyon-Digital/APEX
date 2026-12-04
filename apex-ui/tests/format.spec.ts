import { expect, test, type Page } from '@playwright/test';

async function format(page: Page, calls: [string, ...unknown[]][]): Promise<string[]> {
  await page.goto('/');
  return page.evaluate(async (calls) => {
    const path = '/src/lib/format.ts';
    const module = await import(path);
    return calls.map(([name, ...args]) => String(module[name](...args)));
  }, calls);
}

test('prices use the grouping and precision of the instrument', async ({ page }) => {
  expect(await format(page, [
    ['formatPrice', 1234567.5, 'RELIANCE.NS'],
    ['formatPrice', 1234567.5, 'AAPL'],
    ['formatPrice', 0.5, 'AAPL'],
    ['formatPrice', 81103.547466, 'BTC-USD'],
    ['formatPrice', 150.123456, 'SOLUSDT'],
    ['formatPrice', 0.0000123456, 'SHIB-USD'],
    ['formatPrice', 1.083456, 'EURUSD=X'],
    ['formatPrice', 151.2345, 'USDJPY=X'],
    ['formatPrice', 1234567.5],
  ])).toEqual(['12,34,567.50', '1,234,567.50', '0.5000', '81,103.55', '150.12', '0.0000123456', '1.08346', '151.235', '12,34,567.50']);
});

test('small quantities are never shown as nothing', async ({ page }) => {
  expect(await format(page, [
    ['formatQuantity', 10], ['formatQuantity', 1.5], ['formatQuantity', 0.00001], ['formatQuantity', 0.12345678],
  ])).toEqual(['10', '1.5', '0.00001', '0.12345678']);
});

test('the currency comes from the instrument', async ({ page }) => {
  expect(await format(page, [
    ['currencyOf', 'RELIANCE.NS'], ['currencyOf', 'NFO:NIFTY26DECFUT'], ['currencyOf', 'AAPL'], ['currencyOf', 'BTCUSDT'],
    ['currencyOf', 'ETH/BTC'], ['currencyOf', 'USDINR=X'], ['currencyOf', '^GSPC'],
  ])).toEqual(['INR', 'INR', 'USD', 'USDT', 'BTC', 'INR', '']);
});
