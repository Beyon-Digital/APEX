/** Building the newest chart candle from live quotes. */

export interface Bar {
  time: number;
  open: number;
  high: number;
  low: number;
  close: number;
  volume: number;
}

/** The fields of a quote the live candle needs. Open, high, low and volume are for the whole day. */
export interface LiveQuote {
  last: number;
  open: number;
  high: number;
  low: number;
  volume: number;
}

export interface LiveState {
  bar: Bar | null;
  /** Day volume last seen, to turn the running total into per-bar volume. */
  dayVolume: number | null;
}

export const emptyLiveState = (): LiveState => ({ bar: null, dayVolume: null });

const positive = (value: number, fallback: number) => (value > 0 ? value : fallback);

/**
 * The newest candle after one quote. `stored` is the last candle from history: when it covers the
 * same bucket the live candle continues it rather than replacing it.
 */
export function applyTick(
  state: LiveState,
  tick: { quote: LiveQuote; bucket: number; daily: boolean; stored: Bar | null },
): LiveState {
  const { quote, bucket, daily, stored } = tick;
  const { last } = quote;
  const current = state.bar?.time === bucket ? state.bar : stored?.time === bucket ? stored : null;
  // Volume traded since the previous quote. The first quote seen tells nothing about the bar, and a
  // total that went down means the day restarted.
  const traded = state.dayVolume === null ? 0 : quote.volume >= state.dayVolume ? quote.volume - state.dayVolume : quote.volume;

  const open = current?.open ?? (daily ? positive(quote.open, last) : last);
  const high = Math.max(current?.high ?? last, last, daily ? positive(quote.high, last) : last);
  const low = Math.min(current?.low ?? last, last, daily ? positive(quote.low, last) : last);
  // A daily candle's volume is the day's total itself.
  const volume = daily ? Math.max(current?.volume ?? 0, quote.volume) : (current?.volume ?? 0) + traded;

  return { bar: { time: bucket, open, high, low, close: last, volume }, dayVolume: quote.volume };
}
