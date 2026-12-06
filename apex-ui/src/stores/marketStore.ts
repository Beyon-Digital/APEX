import { create } from 'zustand';
import { persist } from 'zustand/middleware';
import type { QuoteDto } from '../lib/types';
import { allSymbols, DEFAULT_COLUMNS, DEFAULT_LIST_NAME, listNameError, orderColumns, readLists, type WatchColumn, type WatchList } from '../lib/watchlists';

/** Something removed that can be put back. */
export type Removal =
  | { kind: 'symbol'; listId: string; listName: string; symbol: string; index: number; feed?: string }
  | { kind: 'list'; list: WatchList; index: number; feeds: Record<string, string> };

const KEEP_REMOVALS = 20;
/** What a new install watches. */
export const STARTER_SYMBOLS: readonly string[] = ['RELIANCE.NS', 'TCS.NS', 'HDFCBANK.NS', 'INFY.NS', 'AAPL', 'MSFT', 'GOOGL'];
const START: WatchList = { id: 'default', name: DEFAULT_LIST_NAME, symbols: [...STARTER_SYMBOLS] };

interface MarketState {
  quotes: Map<string, QuoteDto>;
  lists: WatchList[];
  activeListId: string;
  /** Every symbol on any list: what is streamed, and what other panels offer. Kept from `lists`. */
  watchlist: string[];
  /** Columns of the watchlist besides Symbol. */
  columns: WatchColumn[];
  /** Newest last. */
  removals: Removal[];
  /** The offer to undo has been dismissed until something else is removed. */
  undoDismissed: boolean;
  lastQuoteAt: number | null;
  /** Whether quotes have been asked for at least once, and why the last read got none. */
  quotesRead: boolean;
  quoteError: string | null;
  /** Data feed pinned per symbol (adapter id). Absent = automatic. */
  providerPrefs: Record<string, string>;
  setProviderPref: (symbol: string, adapterId: string | null) => void;
  updateQuote: (quote: QuoteDto) => void;
  updateQuotes: (quotes: QuoteDto[]) => void;
  noteQuoteRead: (error: string | null) => void;
  /** Drop what is held for tickers whose source no longer stands, such as a plugin's. */
  forgetQuotes: (symbols: string[]) => void;
  /** Add to a list, or to the one shown. */
  addToWatchlist: (symbol: string, listId?: string) => void;
  /** Remove from the list shown. */
  removeFromWatchlist: (symbol: string) => void;
  /** Put back the last thing removed. */
  undoRemoval: () => void;
  dismissUndo: () => void;
  /** Returns why not, or `null` once made and shown. */
  createList: (name: string) => string | null;
  renameList: (id: string, name: string) => string | null;
  /** The last list stays. */
  deleteList: (id: string) => void;
  showList: (id: string) => void;
  toggleColumn: (column: WatchColumn) => void;
  resetColumns: () => void;
  getQuote: (symbol: string) => QuoteDto | undefined;
}

export const activeList = (state: Pick<MarketState, 'lists' | 'activeListId'>): WatchList =>
  state.lists.find((l) => l.id === state.activeListId) ?? state.lists[0];

/** New lists, with the streamed symbols following and keeping their identity when they do not change. */
function withLists(state: MarketState, lists: WatchList[]): Pick<MarketState, 'lists' | 'watchlist'> {
  const next = allSymbols(lists);
  const same = next.length === state.watchlist.length && next.every((symbol) => state.watchlist.includes(symbol));
  return { lists, watchlist: same ? state.watchlist : next };
}

const remember = (state: MarketState, removal: Removal) => ({ removals: [...state.removals, removal].slice(-KEEP_REMOVALS), undoDismissed: false });

/** Pinned feeds of symbols that are still on some list. */
const keptPrefs = (prefs: Record<string, string>, watched: string[]) => Object.fromEntries(Object.entries(prefs).filter(([symbol]) => watched.includes(symbol)));

export const useMarketStore = create<MarketState>()(
  persist(
    (set, get) => ({
      quotes: new Map(),
      lists: [START],
      activeListId: START.id,
      watchlist: START.symbols,
      columns: DEFAULT_COLUMNS,
      removals: [],
      undoDismissed: false,
      lastQuoteAt: null,
      quotesRead: false,
      quoteError: null,
      providerPrefs: {},

      setProviderPref: (symbol, adapterId) => {
        set((state) => {
          const next = { ...state.providerPrefs };
          if (adapterId) next[symbol] = adapterId;
          else delete next[symbol];
          return { providerPrefs: next };
        });
      },

      updateQuote: (quote: QuoteDto) => get().updateQuotes([quote]),

      // One change to the store per batch, however many symbols it carries.
      updateQuotes: (incoming: QuoteDto[]) => {
        set((state) => {
          let quotes: Map<string, QuoteDto> | null = null;
          let lastQuoteAt = state.lastQuoteAt;
          for (const quote of incoming) {
            const time = Date.parse(quote.updated_at);
            const previous = (quotes ?? state.quotes).get(quote.symbol);
            // A pinned feed is the user's explicit choice. A delayed feed's timestamps are older
            // than the live quote it replaced, and ignoring them would freeze the row.
            const pinned = Boolean(state.providerPrefs[quote.symbol]);
            if (!pinned && previous && Number.isFinite(Date.parse(previous.updated_at)) && (!Number.isFinite(time) || time < Date.parse(previous.updated_at))) continue;
            quotes ??= new Map(state.quotes);
            quotes.set(quote.symbol, quote);
            if (Number.isFinite(time) && time <= Date.now() + 5_000) lastQuoteAt = Math.max(lastQuoteAt ?? 0, time);
          }
          return quotes ? { quotes, lastQuoteAt } : state;
        });
      },

      forgetQuotes: (symbols) => set((state) => {
        if (!symbols.some((symbol) => state.quotes.has(symbol))) return state;
        const quotes = new Map(state.quotes);
        symbols.forEach((symbol) => quotes.delete(symbol));
        return { quotes };
      }),

      noteQuoteRead: (quoteError) => set((state) => (state.quotesRead && state.quoteError === quoteError ? state : { quotesRead: true, quoteError })),

      addToWatchlist: (symbol: string, listId?: string) => {
        set((state) => {
          const list = state.lists.find((l) => l.id === listId) ?? activeList(state);
          if (list.symbols.includes(symbol)) return state;
          return withLists(state, state.lists.map((l) => (l.id === list.id ? { ...l, symbols: [...l.symbols, symbol] } : l)));
        });
      },

      removeFromWatchlist: (symbol: string) => {
        set((state) => {
          const list = activeList(state);
          const index = list.symbols.indexOf(symbol);
          if (index < 0) return state;
          const next = withLists(state, state.lists.map((l) => (l.id === list.id ? { ...l, symbols: l.symbols.filter((s) => s !== symbol) } : l)));
          return {
            ...next,
            providerPrefs: keptPrefs(state.providerPrefs, next.watchlist),
            ...remember(state, { kind: 'symbol', listId: list.id, listName: list.name, symbol, index, feed: state.providerPrefs[symbol] }),
          };
        });
      },

      undoRemoval: () => {
        set((state) => {
          const last = state.removals[state.removals.length - 1];
          if (!last) return state;
          const removals = state.removals.slice(0, -1);
          if (last.kind === 'list') {
            // A list made since under the same name keeps it.
            const name = listNameError(last.list.name, state.lists) ? `${last.list.name} (restored)` : last.list.name;
            const lists = [...state.lists];
            lists.splice(Math.min(last.index, lists.length), 0, { ...last.list, name });
            return { ...withLists(state, lists), activeListId: last.list.id, removals, providerPrefs: { ...last.feeds, ...state.providerPrefs } };
          }
          const list = state.lists.find((l) => l.id === last.listId);
          if (!list) return { removals };
          const symbols = [...list.symbols];
          if (!symbols.includes(last.symbol)) symbols.splice(Math.min(last.index, symbols.length), 0, last.symbol);
          return {
            ...withLists(state, state.lists.map((l) => (l.id === list.id ? { ...l, symbols } : l))),
            activeListId: list.id,
            removals,
            providerPrefs: last.feed && !state.providerPrefs[last.symbol] ? { ...state.providerPrefs, [last.symbol]: last.feed } : state.providerPrefs,
          };
        });
      },

      dismissUndo: () => set({ undoDismissed: true }),

      createList: (name) => {
        const state = get();
        const error = listNameError(name, state.lists);
        if (error) return error;
        const list: WatchList = { id: crypto.randomUUID(), name: name.trim(), symbols: [] };
        set({ lists: [...state.lists, list], activeListId: list.id });
        return null;
      },

      renameList: (id, name) => {
        const state = get();
        const error = listNameError(name, state.lists, id);
        if (error) return error;
        set({ lists: state.lists.map((l) => (l.id === id ? { ...l, name: name.trim() } : l)) });
        return null;
      },

      deleteList: (id) => {
        set((state) => {
          const index = state.lists.findIndex((l) => l.id === id);
          if (index < 0 || state.lists.length < 2) return state;
          const list = state.lists[index];
          const lists = state.lists.filter((l) => l.id !== id);
          const next = withLists(state, lists);
          const feeds = Object.fromEntries(Object.entries(state.providerPrefs).filter(([symbol]) => !next.watchlist.includes(symbol)));
          return {
            ...next,
            activeListId: state.activeListId === id ? lists[Math.max(index - 1, 0)].id : state.activeListId,
            providerPrefs: keptPrefs(state.providerPrefs, next.watchlist),
            ...remember(state, { kind: 'list', list, index, feeds }),
          };
        });
      },

      showList: (id) => set((state) => (state.lists.some((l) => l.id === id) ? { activeListId: id } : state)),

      toggleColumn: (column) => set((state) => ({
        columns: orderColumns(state.columns.includes(column) ? state.columns.filter((c) => c !== column) : [...state.columns, column]),
      })),
      resetColumns: () => set({ columns: DEFAULT_COLUMNS }),

      getQuote: (symbol: string) => get().quotes.get(symbol),
    }),
    {
      name: 'market-storage',
      // `watchlist` is saved too, so an older build still finds its symbols.
      partialize: (state) => ({
        lists: state.lists, activeListId: state.activeListId, watchlist: state.watchlist, columns: state.columns, providerPrefs: state.providerPrefs,
      }),
      merge: (persisted, current) => {
        const saved = (persisted ?? {}) as { lists?: unknown; activeListId?: unknown; watchlist?: unknown; columns?: unknown; providerPrefs?: Record<string, string> };
        let lists = readLists(saved.lists);
        // Saved before there were lists: the one watchlist becomes the first list.
        if (lists.length === 0) lists = Array.isArray(saved.watchlist) ? readLists([{ ...START, symbols: saved.watchlist }]) : current.lists;
        return {
          ...current,
          lists,
          activeListId: lists.some((l) => l.id === saved.activeListId) ? (saved.activeListId as string) : lists[0].id,
          watchlist: allSymbols(lists),
          columns: Array.isArray(saved.columns) ? orderColumns(saved.columns as string[]) : current.columns,
          providerPrefs: saved.providerPrefs ?? current.providerPrefs,
        };
      },
    }
  )
);
