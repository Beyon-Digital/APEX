import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { SortingState } from '@tanstack/react-table';
import { useShallow } from 'zustand/react/shallow';
import { CircleAlert, Columns3, Ellipsis, Plus, X } from 'lucide-react';
import { addSymbolToWatchlist } from '../../lib/watchlistActions';
import { refreshQuotes } from '../../lib/quotes';
import { getSymbolFeeds } from '../../lib/tauri';
import type { SymbolFeedDto } from '../../lib/types';
import { WATCH_COLUMNS } from '../../lib/watchlists';
import { sortSymbols } from '../../lib/watchlistValues';
import { useUiStore } from '../../stores/uiStore';
import { activeList, useMarketStore } from '../../stores/marketStore';
import { DataGrid } from '../app/DataGrid';
import { SymbolSearch } from '../common/SymbolSearch';
import { usePluginStore } from '../plugins/pluginStore';
import { Button } from '../ui/button';
import { DropdownMenu, DropdownMenuCheckboxItem, DropdownMenuContent, DropdownMenuItem, DropdownMenuLabel, DropdownMenuTrigger } from '../ui/dropdown-menu';
import { Select } from '../ui/select';
import { ListNameForm } from './ListNameForm';
import { watchlistColumns } from './watchlistColumns';
import { WatchlistFeeds } from './watchlistFeeds';

const FEEDS_MS = 6000;
const icon = (Icon: typeof X) => <Icon size={16} strokeWidth={1.5} aria-hidden="true" />;

/** Where focus should go once the panel has redrawn. */
type Focus = { to: 'undo' } | { to: 'row'; symbol: string } | { to: 'list' } | { to: 'menu' } | { to: 'add' };

interface WatchlistProps {
  onSelectSymbol?: (symbol: string) => void;
  selectedSymbol?: string;
}

export const Watchlist: React.FC<WatchlistProps> = ({ onSelectSymbol, selectedSymbol }) => {
  const lists = useMarketStore((s) => s.lists);
  const list = useMarketStore(activeList);
  const watched = useMarketStore((s) => s.watchlist);
  const chosen = useMarketStore((s) => s.columns);
  const removals = useMarketStore((s) => s.removals);
  const dismissed = useMarketStore((s) => s.undoDismissed);
  const quoteError = useMarketStore((s) => s.quoteError);
  const { showList, createList, renameList, deleteList, removeFromWatchlist, undoRemoval, dismissUndo, toggleColumn, resetColumns } = useMarketStore.getState();

  const [adding, setAdding] = useState(false);
  const [addStatus, setAddStatus] = useState<{ kind: 'idle' | 'checking' | 'error'; message?: string }>({ kind: 'idle' });
  const [naming, setNaming] = useState<'new' | 'rename' | null>(null);
  // The setup checklist asks for the add field from outside.
  const addAsked = useUiStore((s) => s.addSymbolAsked);
  useEffect(() => {
    if (!addAsked) return;
    setAdding(true);
    useUiStore.getState().addSymbolOpened();
  }, [addAsked]);
  const [retrying, setRetrying] = useState(false);

  const [feeds, setFeeds] = useState<Record<string, SymbolFeedDto>>({});
  // A change to a data plugin changes which feeds there are, so they are read again at once.
  const plugins = usePluginStore((s) => s.revision);
  // A source chosen elsewhere (Connections) is read at once, not at the next poll.
  const chosenSources = useMarketStore((s) => s.providerPrefs);
  const loadFeeds = useCallback(async () => {
    try {
      const found = await getSymbolFeeds(watched);
      if (Array.isArray(found)) setFeeds(Object.fromEntries(found.map((f) => [f.symbol, f])));
    } catch {
      // Feed info is a nicety; the watchlist works without it.
    }
  }, [watched]);
  useEffect(() => {
    void loadFeeds();
    const timer = setInterval(() => void loadFeeds(), FEEDS_MS);
    return () => clearInterval(timer);
  }, [loadFeeds, chosenSources, plugins]);
  const refreshFeeds = useCallback(() => void loadFeeds(), [loadFeeds]);

  const [sorting, setSorting] = useState<SortingState>([]);
  const by = sorting[0];
  // Redraws only when the order changes, not on every quote: each cell watches its own symbol.
  const rows = useMarketStore(useShallow((s) => sortSymbols(activeList(s).symbols, s.quotes, by?.id ?? null, by?.desc ?? false)));
  const columns = useMemo(() => watchlistColumns(chosen), [chosen]);
  const feedContext = useMemo(() => ({ feeds, refresh: refreshFeeds }), [feeds, refreshFeeds]);

  const panel = useRef<HTMLDivElement>(null);
  const [focus, setFocus] = useState<Focus | null>(null);
  useEffect(() => {
    if (!focus) return;
    setFocus(null);
    const find = (testId: string) => panel.current?.querySelector<HTMLElement>(`[data-testid="${testId}"]`);
    const target = focus.to === 'undo' ? find('watchlist-undo-button')
      : focus.to === 'row' ? find(`watchlist-item-${focus.symbol}`)
        : find(focus.to === 'list' ? 'watchlist-list-select' : focus.to === 'menu' ? 'watchlist-list-menu' : 'watchlist-add-button');
    target?.focus();
  }, [focus]);
  // A menu hands focus back to its button as it closes; this runs instead when something else wants it.
  const afterMenu = useRef<Focus | 'name' | null>(null);
  const nameInput = useRef<HTMLInputElement>(null);

  const remove = (symbol: string) => {
    removeFromWatchlist(symbol);
    setFocus({ to: 'undo' });
  };
  const undo = () => {
    const last = removals[removals.length - 1];
    if (!last) return;
    undoRemoval();
    if (removals.length === 1 || dismissed) setFocus(last.kind === 'symbol' ? { to: 'row', symbol: last.symbol } : { to: 'list' });
  };
  const onKeyDown = (event: React.KeyboardEvent) => {
    const typing = (event.target as Element).closest('input, textarea');
    if (!typing && (event.ctrlKey || event.metaKey) && !event.shiftKey && event.key.toLowerCase() === 'z' && removals.length > 0) {
      event.preventDefault();
      undo();
    }
  };

  // A symbol picked from search results is known-good. A hand-typed one must
  // produce a quote before it is saved, so typos don't become dead rows.
  const handlePick = async (symbol: string, known: boolean) => {
    if (!known) setAddStatus({ kind: 'checking', message: `Checking ${symbol}…` });
    const result = await addSymbolToWatchlist(symbol, known);
    setAddStatus(result.ok ? { kind: 'idle' } : { kind: 'error', message: result.message });
  };
  const closeAdd = () => { setAdding(false); setAddStatus({ kind: 'idle' }); setFocus({ to: 'add' }); };

  const retry = async () => {
    setRetrying(true);
    try { await refreshQuotes(watched); } finally { setRetrying(false); }
  };

  const last = dismissed ? undefined : removals[removals.length - 1];
  const removedText = !last ? '' : last.kind === 'list'
    ? `Deleted the list ${last.list.name}.`
    : `Removed ${last.symbol} from ${lists.find((l) => l.id === last.listId)?.name ?? last.listName}.`;

  return (
    <div ref={panel} className="flex h-full min-h-0 flex-col" data-testid="watchlist-panel" onKeyDown={onKeyDown}>
      <div className="flex shrink-0 items-center gap-1 border-b border-border p-2">
        <Select size="compact" className="mr-auto min-w-0 flex-1" aria-label="Watchlist" value={list.id} onChange={(e) => { setNaming(null); showList(e.target.value); }} data-testid="watchlist-list-select">
          {lists.map((l) => <option key={l.id} value={l.id}>{l.name}</option>)}
        </Select>
        <DropdownMenu modal={false}>
          <DropdownMenuTrigger asChild>
            <Button variant="ghost" size="icon" aria-label="List actions" title="List actions" data-testid="watchlist-list-menu">{icon(Ellipsis)}</Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent
            align="end"
            onCloseAutoFocus={(event) => {
              const next = afterMenu.current;
              if (!next) return;
              afterMenu.current = null;
              event.preventDefault();
              if (next === 'name') nameInput.current?.focus();
              else setFocus(next);
            }}
          >
            <DropdownMenuItem onSelect={() => { afterMenu.current = 'name'; setNaming('new'); }} data-testid="watchlist-list-new">New list</DropdownMenuItem>
            <DropdownMenuItem onSelect={() => { afterMenu.current = 'name'; setNaming('rename'); }} data-testid="watchlist-list-rename">Rename list</DropdownMenuItem>
            <DropdownMenuItem
              disabled={lists.length < 2}
              title={lists.length < 2 ? 'The last list cannot be deleted.' : undefined}
              onSelect={() => { afterMenu.current = { to: 'undo' }; setNaming(null); deleteList(list.id); }}
              className="text-danger"
              data-testid="watchlist-list-delete"
            >
              Delete list
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
        <DropdownMenu modal={false}>
          <DropdownMenuTrigger asChild>
            <Button variant="ghost" size="icon" aria-label="Columns" title="Columns" data-testid="watchlist-columns">{icon(Columns3)}</Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            <DropdownMenuLabel>Columns</DropdownMenuLabel>
            {WATCH_COLUMNS.map((column) => (
              <DropdownMenuCheckboxItem
                key={column.id}
                checked={chosen.includes(column.id)}
                onCheckedChange={() => { setSorting([]); toggleColumn(column.id); }}
                // Stays open: columns are usually chosen several at a time.
                onSelect={(event) => event.preventDefault()}
                data-testid={`watchlist-column-${column.id}`}
              >
                {column.label}
              </DropdownMenuCheckboxItem>
            ))}
            <DropdownMenuItem onSelect={() => { setSorting([]); resetColumns(); }} data-testid="watchlist-columns-reset">Reset to default</DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
        <Button variant="ghost" size="icon" aria-label="Add symbol" title="Add symbol" aria-expanded={adding} onClick={() => setAdding(!adding)} data-testid="watchlist-add-button">{icon(Plus)}</Button>
      </div>

      {adding && (
        <div className="shrink-0 border-b border-border px-3 py-2" data-testid="watchlist-add-form">
          <SymbolSearch
            autoFocus
            inputTestId="watchlist-symbol-input"
            confirmTestId="watchlist-confirm-add"
            localSymbols={watched}
            onPick={handlePick}
            onCancel={closeAdd}
          />
          {addStatus.kind !== 'idle' && (
            <p role={addStatus.kind === 'error' ? 'alert' : 'status'} className={addStatus.kind === 'error' ? 'mt-1 text-xs text-danger' : 'mt-1 text-xs text-text-3'} data-testid="watchlist-add-status">
              {addStatus.message}
            </p>
          )}
          <p className="mt-1 text-xs text-text-3">Type a ticker or company, ↑↓ to choose, Enter to add, Esc to close.</p>
        </div>
      )}

      {naming && (
        <ListNameForm
          key={`${naming}-${list.id}`}
          inputRef={nameInput}
          label={naming === 'new' ? 'New list name' : 'List name'}
          initial={naming === 'new' ? '' : list.name}
          save={(name) => (naming === 'new' ? createList(name) : renameList(list.id, name))}
          onDone={() => { setNaming(null); setFocus({ to: 'menu' }); }}
        />
      )}

      {last && (
        <div role="status" className="flex shrink-0 flex-wrap items-center gap-1 border-b border-border px-3 py-1 text-xs text-text" data-testid="watchlist-undo">
          <span className="min-w-0 flex-1 break-words">{removedText}</span>
          <Button size="compact" onClick={undo} data-testid="watchlist-undo-button">Undo</Button>
          <Button size="icon" variant="ghost" aria-label="Dismiss" onClick={() => { dismissUndo(); setFocus({ to: 'add' }); }}>{icon(X)}</Button>
        </div>
      )}

      {quoteError && (
        <div role="alert" className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-1 text-xs text-text" data-testid="watchlist-quote-error">
          <CircleAlert size={16} strokeWidth={1.5} className="shrink-0 text-danger" aria-hidden="true" />
          <span className="min-w-0 flex-1 break-words">Could not read quotes: {quoteError}</span>
          <Button size="compact" disabled={retrying} onClick={() => void retry()}>Try again</Button>
        </div>
      )}

      <WatchlistFeeds.Provider value={feedContext}>
        <DataGrid
          label="Watchlist"
          fitContent
          columns={columns}
          rows={rows}
          rowKey={(symbol) => symbol}
          rowTestId={(symbol) => `watchlist-item-${symbol}`}
          loading={false}
          error={null}
          onRetry={() => void retry()}
          empty={{ message: 'This list is empty.', actionLabel: 'Add a symbol', onAction: () => setAdding(true) }}
          actions={(symbol) => [{ id: 'remove', label: `Remove ${symbol}`, icon: icon(X), testId: 'watchlist-remove-button', onSelect: () => remove(symbol) }]}
          actionSlots={1}
          sort={{ state: sorting, onChange: setSorting }}
          selected={(symbol) => symbol === selectedSymbol}
          onRowClick={onSelectSymbol}
          onActivate={onSelectSymbol}
          onRowKey={(symbol, event) => {
            if (event.key !== 'Delete' && event.key !== 'Backspace') return;
            event.preventDefault();
            remove(symbol);
          }}
        />
      </WatchlistFeeds.Provider>
    </div>
  );
};
