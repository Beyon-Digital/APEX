import { expect, test } from '@playwright/test';

test('the order book redraws when depth arrives, not thirty times a second', async ({ page }) => {
  await page.addInitScript(() => {
    const counts = { fills: 0 };
    (window as unknown as { __draws: typeof counts }).__draws = counts;
    const original = CanvasRenderingContext2D.prototype.fillRect;
    CanvasRenderingContext2D.prototype.fillRect = function (this: CanvasRenderingContext2D, ...args) {
      if (this.canvas.closest('[data-testid="orderbook-heatmap"]')) counts.fills += 1;
      return original.apply(this, args);
    };
  });
  await page.goto('/');
  await page.getByTestId('tab-book').click();
  await expect(page.getByTestId('orderbook-heatmap')).toBeVisible();
  const draws = () => page.evaluate(() => (window as unknown as { __draws: { fills: number } }).__draws.fills);
  await expect.poll(draws).toBeGreaterThan(0);
  const before = await draws();
  await page.waitForTimeout(2000);
  const during = (await draws()) - before;
  // The book is read every two seconds; a frame loop would draw about sixty times.
  expect(during).toBeLessThan(12);
});

test('a batch of quotes changes the market store once', async ({ page }) => {
  await page.goto('/');
  const changes = await page.evaluate(async () => {
    const path = '/src/stores/marketStore.ts';
    const { useMarketStore } = await import(path);
    let count = 0;
    const stop = useMarketStore.subscribe(() => { count += 1; });
    const updated_at = new Date(Date.now() + 1000).toISOString();
    const quote = (symbol: string) => ({ symbol, bid: 1, ask: 1, last: 7, open: 1, high: 1, low: 1, volume: 1, change_pct: 0, vwap: 1, updated_at });
    useMarketStore.getState().updateQuotes(['AAA', 'BBB', 'CCC'].map(quote));
    stop();
    return { count, held: ['AAA', 'BBB', 'CCC'].map((s) => useMarketStore.getState().quotes.get(s)?.last) };
  });
  expect(changes).toEqual({ count: 1, held: [7, 7, 7] });
});
