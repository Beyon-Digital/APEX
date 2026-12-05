// Named watchlists and the columns the watchlist can show.

export interface WatchList {
  id: string;
  name: string;
  symbols: string[];
}

export const DEFAULT_LIST_NAME = 'Watchlist';
const NAME_LIMIT = 40;

/** Columns besides Symbol, which is always shown. */
export const WATCH_COLUMNS = [
  { id: 'last', label: 'Last' },
  { id: 'change', label: 'Change %' },
  { id: 'bid', label: 'Bid' },
  { id: 'ask', label: 'Ask' },
  { id: 'spread', label: 'Spread' },
  { id: 'volume', label: 'Volume' },
  { id: 'open', label: 'Open' },
  { id: 'high', label: 'High' },
  { id: 'low', label: 'Low' },
  { id: 'vwap', label: 'VWAP' },
  { id: 'updated', label: 'Updated' },
  { id: 'source', label: 'Source' },
] as const;

export type WatchColumn = (typeof WATCH_COLUMNS)[number]['id'];

export const DEFAULT_COLUMNS: WatchColumn[] = ['last', 'change', 'source'];

/** Chosen columns in the order they are always shown; unknown ids are dropped. */
export const orderColumns = (chosen: readonly string[]): WatchColumn[] =>
  WATCH_COLUMNS.map((c) => c.id).filter((id) => chosen.includes(id));

/** Every symbol on any list, each once: what the app keeps streaming. */
export const allSymbols = (lists: WatchList[]): string[] => [...new Set(lists.flatMap((list) => list.symbols))];

/** Why a list cannot take this name; `null` when it can. */
export function listNameError(name: string, lists: WatchList[], renaming?: string): string | null {
  const wanted = name.trim();
  if (!wanted) return 'Give the list a name.';
  if (wanted.length > NAME_LIMIT) return `Keep the name to ${NAME_LIMIT} characters.`;
  if (lists.some((l) => l.id !== renaming && l.name.toLowerCase() === wanted.toLowerCase())) return 'There is already a list with this name.';
  return null;
}

/** Lists as saved, with anything malformed left out. */
export function readLists(saved: unknown): WatchList[] {
  if (!Array.isArray(saved)) return [];
  const seen = new Set<string>();
  return saved.flatMap((entry): WatchList[] => {
    const e = entry as Partial<WatchList> | null;
    if (!e || typeof e.id !== 'string' || typeof e.name !== 'string' || !Array.isArray(e.symbols) || seen.has(e.id)) return [];
    seen.add(e.id);
    return [{ id: e.id, name: e.name, symbols: [...new Set(e.symbols.filter((s): s is string => typeof s === 'string' && s.length > 0))] }];
  });
}
