// Central formatting utilities — never use toString() on prices.

type Market = 'india' | 'fx' | 'crypto' | 'index' | 'other';

const INDIAN = /\.(NS|BO)$|^(NSE|BSE|NFO|MCX|CDS):/;
const INDIAN_INDEX = /^\^(NSE|BSE|CNX)/;
const FX = /^([A-Z]{3})?([A-Z]{3})=X$/;
const CRYPTO_PAIR = /^[A-Z0-9]{2,10}[-/](USD|USDT|USDC|BTC|ETH|EUR|GBP|INR)$/;
const CRYPTO_JOINED = /^[A-Z0-9]{2,10}?(USDT|USDC)$/;

function classify(symbol: string): { market: Market; currency: string } {
  const s = symbol.trim().toUpperCase();
  if (INDIAN.test(s) || INDIAN_INDEX.test(s)) return { market: 'india', currency: 'INR' };
  const fx = FX.exec(s);
  if (fx) return { market: 'fx', currency: fx[2] };
  const pair = CRYPTO_PAIR.exec(s) ?? CRYPTO_JOINED.exec(s);
  if (pair) return { market: 'crypto', currency: pair[1] };
  if (s.startsWith('^') || s.includes('=')) return { market: 'index', currency: '' };
  return { market: 'other', currency: 'USD' };
}

/** The currency a symbol is quoted in, or '' when it has none (an index). */
export function currencyOf(symbol: string): string {
  return classify(symbol).currency;
}

const formatters = new Map<string, Intl.NumberFormat>();
function numberFormat(locale: string, options: Intl.NumberFormatOptions): Intl.NumberFormat {
  const key = locale + JSON.stringify(options);
  let found = formatters.get(key);
  if (!found) {
    found = new Intl.NumberFormat(locale, options);
    formatters.set(key, found);
  }
  return found;
}

const fixed = (locale: string, digits: number) => numberFormat(locale, { minimumFractionDigits: digits, maximumFractionDigits: digits });

/**
 * A price. With a symbol, grouping and precision follow the instrument: Indian grouping for Indian
 * markets, pips for currencies, and enough digits for cheap crypto and penny stocks. Without one it
 * is an amount in the account currency.
 */
export function formatPrice(value: number, symbol?: string): string {
  if (!symbol) return fixed('en-IN', 2).format(value);
  const { market, currency } = classify(symbol);
  const size = Math.abs(value);
  if (market === 'india') return fixed('en-IN', 2).format(value);
  if (market === 'fx') return fixed('en-US', currency === 'JPY' ? 3 : currency === 'INR' ? 4 : 5).format(value);
  if (market === 'crypto') {
    if (size >= 100 || size === 0) return fixed('en-US', 2).format(value);
    if (size >= 1) return fixed('en-US', 4).format(value);
    return numberFormat('en-US', { maximumSignificantDigits: 6 }).format(value);
  }
  return fixed('en-US', size >= 1 || size === 0 ? 2 : 4).format(value);
}

/** A whole count, such as traded volume, grouped the way the instrument's market writes it. */
export function formatCount(value: number, symbol: string): string {
  return numberFormat(classify(symbol).market === 'india' ? 'en-IN' : 'en-US', { maximumFractionDigits: 8 }).format(value);
}

export function formatVolume(value: number): string {
  return numberFormat('en-IN', { notation: 'compact', maximumFractionDigits: 1 }).format(value);
}

export function formatPct(value: number): string {
  return numberFormat('en-IN', { minimumFractionDigits: 2, maximumFractionDigits: 2, signDisplay: 'always' }).format(value) + '%';
}

export function formatPnl(value: number): string {
  const sign = value >= 0 ? '+' : '';
  return sign + fixed('en-IN', 2).format(value);
}

/** Up to eight decimals, so a small crypto quantity never reads as zero. */
export function formatQuantity(value: number): string {
  return numberFormat('en-US', { maximumFractionDigits: 8, useGrouping: false }).format(value);
}

const dateParts = (at: Date) => Object.fromEntries(
  new Intl.DateTimeFormat('en-US', { day: '2-digit', month: 'short', year: 'numeric', hour: '2-digit', minute: '2-digit', second: '2-digit', hourCycle: 'h23' })
    .formatToParts(at).map((part) => [part.type, part.value]),
);

/** The short name of the local time zone ("IST", "GMT+1") at a moment. */
export function timeZoneLabel(at: Date = new Date()): string {
  return new Intl.DateTimeFormat('en-IN', { timeZoneName: 'short' }).formatToParts(at).find((part) => part.type === 'timeZoneName')?.value ?? 'local';
}

/** A local date and time that always says which zone it is in. The year is left out when it is this one. */
export function formatTimestamp(value: string, now: Date = new Date()): string {
  const at = new Date(value);
  if (Number.isNaN(at.getTime())) return '—';
  const p = dateParts(at);
  const year = at.getFullYear() === now.getFullYear() ? '' : ` ${p.year}`;
  return `${p.day} ${p.month}${year}, ${p.hour}:${p.minute}:${p.second} ${timeZoneLabel(at)}`;
}

/** JSON represents an infinite profit factor as null (no losing trades). */
export function formatProfitFactor(value: number | null, wins: number, losses: number): string {
  if (value === null || !Number.isFinite(value)) return wins > 0 && losses === 0 ? '∞' : '—';
  return value.toFixed(2);
}
