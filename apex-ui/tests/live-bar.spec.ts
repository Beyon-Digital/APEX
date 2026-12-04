import { expect, test, type Page } from '@playwright/test';

type Bar = { time: number; open: number; high: number; low: number; close: number; volume: number };
type Quote = { last: number; open: number; high: number; low: number; volume: number };

/** Feed quotes through the chart's live-bar logic and return the bar after each one. */
async function bars(page: Page, stored: Bar | null, bucket: number, daily: boolean, quotes: Quote[]): Promise<Bar[]> {
  await page.goto('/');
  return page.evaluate(
    async ({ stored, bucket, daily, quotes }) => {
      const path = '/src/lib/liveBar.ts';
      const { applyTick, emptyLiveState } = await import(path);
      let state = emptyLiveState();
      return quotes.map((quote) => {
        state = applyTick(state, { quote, bucket, daily, stored });
        return state.bar;
      });
    },
    { stored, bucket, daily, quotes },
  );
}

const quote = (last: number, volume: number): Quote => ({ last, open: 100, high: 112, low: 95, volume });
const today: Bar = { time: 1000, open: 100, high: 111, low: 96, close: 104, volume: 5000 };

test('the first live tick extends the stored bar instead of flattening it', async ({ page }) => {
  const [first] = await bars(page, today, 1000, false, [quote(105, 900000)]);
  expect(first).toEqual({ time: 1000, open: 100, high: 111, low: 96, close: 105, volume: 5000 });
});

test('the whole day volume is not poured into the first intraday bar', async ({ page }) => {
  const [first, second] = await bars(page, null, 2000, false, [quote(105, 900000), quote(106, 900250)]);
  expect(first.volume).toBe(0);
  expect(second).toEqual({ time: 2000, open: 105, high: 106, low: 105, close: 106, volume: 250 });
});

test('a daily bar takes the day open, range and volume from the quote', async ({ page }) => {
  const [first] = await bars(page, null, 86400, true, [quote(105, 900000)]);
  expect(first).toEqual({ time: 86400, open: 100, high: 112, low: 95, close: 105, volume: 900000 });
});

test('a day volume that restarts counts from zero again', async ({ page }) => {
  const [, second] = await bars(page, null, 2000, false, [quote(105, 900000), quote(106, 40)]);
  expect(second.volume).toBe(40);
});
