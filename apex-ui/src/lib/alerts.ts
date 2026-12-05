// Alert rules as the engine reads them, and the form that makes one.
import { formatQuantity } from './format';
import type { AlertDto } from './types';

export const CONDITIONS = [
  { id: 'price_above', label: 'Price above' },
  { id: 'price_below', label: 'Price below' },
  { id: 'pct_change', label: 'Percent move' },
  { id: 'vwap_cross', label: 'Price at VWAP' },
  { id: 'daily_pnl', label: 'Session P&L below' },
  { id: 'news_keyword', label: 'News keyword' },
] as const;

export type Condition = (typeof CONDITIONS)[number]['id'];

/** Windows a percent move can be measured over; 0 is the feed's change for the session. */
export const WINDOWS = [
  { secs: 0, label: 'The session’s change' },
  { secs: 300, label: 'Within 5 minutes' },
  { secs: 900, label: 'Within 15 minutes' },
  { secs: 3600, label: 'Within 1 hour' },
  { secs: 86_400, label: 'Within 24 hours' },
];

export interface AlertDraft {
  condition: Condition;
  symbol: string;
  value: string;
  windowSecs: number;
  keyword: string;
  newsSymbols: string;
}

export const EMPTY_DRAFT: AlertDraft = { condition: 'price_above', symbol: '', value: '', windowSecs: 0, keyword: '', newsSymbols: '' };

export const needsSymbol = (c: Condition) => c !== 'daily_pnl' && c !== 'news_keyword';
export const needsValue = (c: Condition) => c === 'price_above' || c === 'price_below' || c === 'pct_change' || c === 'daily_pnl';

export const valueLabel = (c: Condition) => (c === 'pct_change' ? 'Move in percent, up or down' : c === 'daily_pnl' ? 'Session P&L below' : 'Price');

export type DraftErrors = Partial<Record<'symbol' | 'value' | 'keyword', string>>;

export function draftErrors(draft: AlertDraft): DraftErrors {
  const errors: DraftErrors = {};
  const { condition } = draft;
  if (needsSymbol(condition) && !draft.symbol.trim()) errors.symbol = 'Enter a symbol.';
  if (needsValue(condition)) {
    const value = Number(draft.value.trim() || NaN);
    if (condition === 'daily_pnl') {
      if (!Number.isFinite(value)) errors.value = 'Enter an amount, such as -5000.';
    } else if (!Number.isFinite(value) || value <= 0) {
      errors.value = condition === 'pct_change' ? 'Enter a percentage above zero.' : 'Enter a price above zero.';
    }
  }
  if (condition === 'news_keyword' && !draft.keyword.trim()) errors.keyword = 'Enter a word or phrase to look for.';
  return errors;
}

const symbolList = (text: string) => [...new Set(text.split(',').map((s) => s.trim().toUpperCase()).filter(Boolean))];

/** The rule a complete draft describes, in the engine's shape. */
export function buildRule(draft: AlertDraft): Record<string, unknown> {
  const symbol = draft.symbol.trim().toUpperCase();
  const value = Number(draft.value);
  switch (draft.condition) {
    case 'price_above': return { PriceAbove: { symbol, threshold: value } };
    case 'price_below': return { PriceBelow: { symbol, threshold: value } };
    case 'pct_change': return { PctChange: { symbol, pct: value, window_secs: draft.windowSecs } };
    case 'vwap_cross': return { VwapCross: { symbol } };
    case 'daily_pnl': return { DailyPnl: { threshold: value } };
    case 'news_keyword': return { NewsKeyword: { pattern: draft.keyword.trim(), symbols: symbolList(draft.newsSymbols) } };
  }
}

const windowText = (secs: number) => {
  const known = WINDOWS.find((w) => w.secs === secs);
  if (secs === 0) return 'in the session';
  return known ? known.label.charAt(0).toLowerCase() + known.label.slice(1) : `within ${secs} seconds`;
};

/** One line saying what a stored rule watches for. */
export function describeRule(json: string): string {
  try {
    const rule = JSON.parse(json) as Record<string, any>;
    if (rule.PriceAbove) return `${rule.PriceAbove.symbol} price above ${formatQuantity(rule.PriceAbove.threshold)}`;
    if (rule.PriceBelow) return `${rule.PriceBelow.symbol} price below ${formatQuantity(rule.PriceBelow.threshold)}`;
    if (rule.PctChange) return `${rule.PctChange.symbol} moves ${formatQuantity(rule.PctChange.pct)}% ${windowText(rule.PctChange.window_secs)}`;
    if (rule.VwapCross) return `${rule.VwapCross.symbol} price at VWAP`;
    if (rule.DailyPnl) return `Daily P&L below ${formatQuantity(rule.DailyPnl.threshold)}`;
    if (rule.NewsKeyword) {
      const only = (rule.NewsKeyword.symbols ?? []).join(', ');
      return `News mentions “${rule.NewsKeyword.pattern}”${only ? ` for ${only}` : ''}`;
    }
  } catch {
    // Shown as stored if it cannot be read.
  }
  return json;
}

/** What will happen, once the draft is complete; `null` until then. */
export function preview(draft: AlertDraft): string | null {
  if (Object.keys(draftErrors(draft)).length > 0) return null;
  const symbol = draft.symbol.trim().toUpperCase();
  const value = needsValue(draft.condition) ? formatQuantity(Number(draft.value)) : '';
  switch (draft.condition) {
    case 'price_above': return `Tells you when ${symbol} trades above ${value}.`;
    case 'price_below': return `Tells you when ${symbol} trades below ${value}.`;
    case 'pct_change': return `Tells you when ${symbol} moves ${value}% or more, up or down, ${windowText(draft.windowSecs)}.`;
    case 'vwap_cross': return `Tells you when the last price of ${symbol} is within 0.01 of its VWAP.`;
    case 'daily_pnl': return `Tells you when the session’s P&L falls below ${value}.`;
    case 'news_keyword': {
      const only = symbolList(draft.newsSymbols).join(', ');
      return `Tells you when a headline or summary${only ? ` about ${only}` : ''} mentions “${draft.keyword.trim()}”.`;
    }
  }
}

/** The engine reports every automation run on the alert event too; those are not alerts. */
export const isAutomationReport = (alert: AlertDto) => alert.severity === 'Info' && alert.message.startsWith('Automation `');
