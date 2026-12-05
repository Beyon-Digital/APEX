import React, { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import {
  flexRender, getCoreRowModel, getSortedRowModel, useReactTable,
  type ColumnDef, type OnChangeFn, type Row, type RowData, type SortingState,
} from '@tanstack/react-table';
import { useVirtualizer } from '@tanstack/react-virtual';
import { ArrowDown, ArrowUp, CircleAlert } from 'lucide-react';
import { cn } from '../../lib/cn';
import { Button } from '../ui/button';
import { RowTabIndex } from './rowTabIndex';

declare module '@tanstack/react-table' {
  // eslint-disable-next-line @typescript-eslint/no-unused-vars
  interface ColumnMeta<TData extends RowData, TValue> {
    /** Numbers read from the right. */
    align?: 'right';
    /** Takes whatever width is left over. */
    grow?: boolean;
    /** Names the header's sort button. */
    headerTestId?: string;
    /** In a grid sized to its content, needs less room before it. */
    tight?: boolean;
  }
}

export interface RowAction {
  id: string;
  /** Names the button; shown as its tooltip too. */
  label: string;
  icon: React.ReactNode;
  testId?: string;
  onSelect: () => void;
  destructive?: boolean;
  disabled?: boolean;
  /** Why it is disabled. */
  reason?: string;
}

interface DataGridProps<T> {
  /** What the rows are, for assistive technology. */
  label: string;
  columns: ColumnDef<T, any>[];
  rows: T[];
  rowKey: (row: T) => string;
  rowTestId: string | ((row: T) => string);
  /** Extra data attributes on a row. */
  rowAttributes?: (row: T) => Record<`data-${string}`, string>;
  loading: boolean;
  /** Why the last read failed. Rows already on screen stay. */
  error: string | null;
  onRetry: () => void;
  empty: { message: string; actionLabel: string; onAction: () => void };
  actions?: (row: T) => RowAction[];
  /** How many buttons a row can have, which sets the width kept for them. */
  actionSlots?: number;
  /** What Enter or a double click does. Never something that sends or cancels by itself. */
  onActivate?: (row: T) => void;
  /** A full-width line under a row, for what does not fit in a cell. */
  detail?: (row: T) => React.ReactNode;
  initialSorting?: SortingState;
  /** The caller sorts the rows itself and owns the order shown in the headers. */
  sort?: { state: SortingState; onChange: OnChangeFn<SortingState> };
  /** What a single click does, for grids where a row is a choice. Buttons in the row keep their own. */
  onRowClick?: (row: T) => void;
  /** Keys the grid does not use itself, pressed on a row. */
  onRowKey?: (row: T, event: React.KeyboardEvent) => void;
  selected?: (row: T) => boolean;
  /** Columns as wide as what is in them, with the least room between: for narrow tiles. */
  fitContent?: boolean;
}

/** Market-data rows (design exception 1). The header is the same height. */
const ROW_PX = 28;
const ACTION_PX = 24;

const cell = 'h-7 border-b border-border px-2 py-0 align-middle';
const pinnedCell = 'bg-surface group-hover:bg-surface-2 group-focus-within:bg-surface-2';
/** Space before a cell in a grid sized to its content. The first two sit closest: the symbol's own length keeps them apart. */
const fitPad = (index: number, tight?: boolean) => (index < 2 || tight ? 'pl-1' : 'pl-2');

/**
 * Widths that leave no column half in view: the one that does not fit starts out of sight, because
 * a number cut part way reads as a different number. The column before it takes up the slack.
 */
function wholeColumns(widths: number[], room: number): number[] {
  let used = 0;
  for (let index = 0; index < widths.length; index += 1) {
    if (used + widths[index] > room) {
      if (index === 0 || used >= room) return widths;
      return widths.map((width, i) => (i === index - 1 ? width + room - used : width));
    }
    used += widths[index];
  }
  return widths;
}

type Slack = { index: number; px: number } | null;

/** Where room has to be kept so that no column starts half in view, from what is on the page. */
function fittedSlack(table: HTMLTableElement): Slack {
  // The buttons' column stays over the right edge, so what is under it is out of sight too.
  const actions = table.querySelector('thead th[data-actions]')?.getBoundingClientRect().width ?? 0;
  const room = (table.parentElement?.clientWidth ?? 0) - actions;
  // Each column as wide as its content: less the room already kept after it.
  const widths = [...table.querySelectorAll<HTMLElement>('thead th[data-column]')]
    .map((th) => th.getBoundingClientRect().width - (parseFloat(th.style.paddingRight) || 0));
  if (widths.reduce((sum, width) => sum + width, 0) <= room + 1) return null;
  let used = 0;
  for (let index = 0; index < widths.length; index += 1) {
    if (used + widths[index] > room + 1) return index > 0 && room - used >= 1 ? { index: index - 1, px: Math.floor(room - used) } : null;
    used += widths[index];
  }
  return null;
}

/**
 * The same for columns sized by their content, which only the page knows: measure them, and give
 * the last one that fits enough room after it to push the next out of sight.
 */
function useWholeFittedColumns(table: HTMLTableElement | null, on: boolean, shape: string): Slack {
  const [slack, setSlack] = useState<Slack>(null);
  const measure = useCallback(() => {
    if (!table || !on) return;
    const next = fittedSlack(table);
    // A pixel either way is rounding, not a reason to draw again.
    setSlack((current) => (current?.index === next?.index && Math.abs((current?.px ?? 0) - (next?.px ?? 0)) <= 1 ? current : next));
  }, [table, on]);
  useLayoutEffect(measure, [measure, shape]);
  useEffect(() => {
    if (!table || !on) return;
    let frame = 0;
    // On the next frame, so that a change made in answer to a resize is not itself reported in the same one.
    const observer = new ResizeObserver(() => { cancelAnimationFrame(frame); frame = requestAnimationFrame(measure); });
    observer.observe(table);
    if (table.parentElement) observer.observe(table.parentElement);
    return () => { cancelAnimationFrame(frame); observer.disconnect(); };
  }, [table, on, measure]);
  return on ? slack : null;
}

/** Centred while there is room, and scrolled from the top when there is not. */
const Centred: React.FC<{ children: React.ReactNode; testId?: string }> = ({ children, testId }) => (
  <div className="flex min-h-0 flex-1 overflow-auto p-2" data-testid={testId}>
    <div className="m-auto flex flex-col items-center gap-2 text-center">{children}</div>
  </div>
);

/**
 * The grid for market data: sorted by TanStack Table, only the rows in view drawn by TanStack
 * Virtual. One row is in the tab order; arrows, Home, End and Page keys move it.
 */
export function DataGrid<T>({
  label, columns, rows, rowKey, rowTestId, rowAttributes, loading, error, onRetry, empty,
  actions, actionSlots = 0, onActivate, detail, initialSorting = [], sort, onRowClick, onRowKey, selected, fitContent,
}: DataGridProps<T>) {
  const [ownSorting, setOwnSorting] = useState<SortingState>(initialSorting);
  const sorting = sort?.state ?? ownSorting;
  const table = useReactTable({
    data: rows,
    columns,
    state: { sorting },
    onSortingChange: sort?.onChange ?? setOwnSorting,
    manualSorting: Boolean(sort),
    getRowId: rowKey,
    getCoreRowModel: getCoreRowModel(),
    getSortedRowModel: getSortedRowModel(),
  });
  const sorted = table.getRowModel().rows;

  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [viewport, setViewport] = useState<{ element: HTMLDivElement | null; width: number }>({ element: null, width: 0 });
  const attach = useCallback((element: HTMLDivElement | null) => {
    scrollRef.current = element;
    setViewport((current) => (current.element === element ? current : { element, width: element?.clientWidth ?? 0 }));
  }, []);
  useEffect(() => {
    const element = viewport.element;
    if (!element) return;
    const observer = new ResizeObserver(() => setViewport({ element, width: element.clientWidth }));
    observer.observe(element);
    return () => observer.disconnect();
  }, [viewport.element]);

  const virtualizer = useVirtualizer({
    count: sorted.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_PX,
    getItemKey: (index) => sorted[index]?.id ?? index,
    overscan: 8,
    scrollMargin: ROW_PX,
    scrollPaddingStart: ROW_PX,
  });

  const [activeKey, setActiveKey] = useState<string | null>(null);
  const found = sorted.findIndex((row) => row.id === activeKey);
  // When the active row goes (cancelled, filtered out), the one that took its place is next.
  const lastIndex = useRef(0);
  const activeIndex = found >= 0 ? found : Math.min(lastIndex.current, Math.max(sorted.length - 1, 0));
  if (found >= 0) lastIndex.current = found;

  const rowElements = useRef(new Map<string, HTMLTableRowElement>());
  const focusWanted = useRef<string | null>(null);
  useEffect(() => {
    if (!focusWanted.current) return;
    const element = rowElements.current.get(focusWanted.current);
    if (!element) return; // not drawn yet: the scroll below brings it in
    focusWanted.current = null;
    element.focus({ preventScroll: true });
  });

  const move = (index: number) => {
    const next = Math.min(Math.max(index, 0), sorted.length - 1);
    const row = sorted[next];
    if (!row) return;
    focusWanted.current = row.id;
    setActiveKey(row.id);
    virtualizer.scrollToIndex(next);
  };

  const onKeyDown = (event: React.KeyboardEvent<HTMLTableRowElement>, row: Row<T>, index: number) => {
    if (event.target !== event.currentTarget || event.altKey || event.ctrlKey || event.metaKey) return;
    const page = Math.max(Math.floor((viewport.element?.clientHeight ?? 0) / ROW_PX) - 2, 1);
    const to: Record<string, number> = {
      ArrowDown: index + 1, ArrowUp: index - 1, PageDown: index + page, PageUp: index - page, Home: 0, End: sorted.length - 1,
    };
    if (event.key in to) {
      event.preventDefault();
      move(to[event.key]);
    } else if (event.key === 'Enter' && onActivate) {
      // Whatever opens takes focus; the same press must not also press its button.
      event.preventDefault();
      onActivate(row.original);
    } else {
      onRowKey?.(row.original, event);
    }
  };

  const onClick = (event: React.MouseEvent<HTMLTableRowElement>, row: Row<T>) => {
    const target = event.target as Element;
    // Menus a cell opens live elsewhere in the page, but their clicks arrive here too.
    if (!event.currentTarget.contains(target) || target.closest('button, a, input, select')) return;
    event.currentTarget.focus({ preventScroll: true });
    onRowClick?.(row.original);
  };

  const [tableElement, setTableElement] = useState<HTMLTableElement | null>(null);
  const leaves = table.getAllLeafColumns();
  const slack = useWholeFittedColumns(tableElement, Boolean(fitContent), `${leaves.map((column) => column.id).join()}:${rows.length}`);
  /** Room kept after a cell so that no column is cut part way. */
  const spare = (index: number) => (slack?.index === index ? { paddingRight: slack.px } : undefined);
  const actionsWidth = actions ? actionSlots * (ACTION_PX + 4) + 12 : 0;
  const widths = wholeColumns(leaves.map((column) => column.getSize()), viewport.width - actionsWidth);
  const minWidth = fitContent ? undefined : widths.reduce((sum, width) => sum + width, actionsWidth);
  const columnCount = leaves.length + (actions ? 1 : 0);
  const items = virtualizer.getVirtualItems();
  const before = items.length ? items[0].start - ROW_PX : 0;
  const after = items.length ? virtualizer.getTotalSize() - (items[items.length - 1].end - ROW_PX) : 0;

  if (error && rows.length === 0 && !loading) {
    return (
      <Centred>
        <p role="alert" className="max-w-reading break-words text-sm text-danger">Could not load {label.toLowerCase()}: {error}</p>
        <Button size="compact" onClick={onRetry}>Try again</Button>
      </Centred>
    );
  }
  if (!loading && rows.length === 0) {
    return (
      <Centred testId="grid-empty">
        <p className="text-sm text-text-2">{empty.message}</p>
        <Button size="compact" onClick={empty.onAction}>{empty.actionLabel}</Button>
      </Centred>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {error && (
        <div role="alert" className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-1 text-xs text-text">
          <CircleAlert size={16} strokeWidth={1.5} className="shrink-0 text-danger" aria-hidden="true" />
          <span className="min-w-0 flex-1 break-words">These rows may be out of date: {error}</span>
          <Button size="compact" onClick={onRetry}>Try again</Button>
        </div>
      )}
      <div ref={attach} className="isolate min-h-0 flex-1 overflow-auto" data-testid={loading && rows.length === 0 ? 'grid-loading' : undefined}>
        <table
          ref={setTableElement}
          role="grid"
          aria-label={label}
          aria-busy={loading}
          aria-rowcount={sorted.length + 1}
          className={cn('w-full border-separate border-spacing-0 text-xs tabular-nums text-text', !fitContent && 'table-fixed')}
          style={{ minWidth }}
        >
          {!fitContent && (
            <colgroup>
              {leaves.map((column, index) => <col key={column.id} style={column.columnDef.meta?.grow ? undefined : { width: widths[index] }} />)}
              {actions && <col style={{ width: actionsWidth }} />}
            </colgroup>
          )}
          <thead>
            {table.getHeaderGroups().map((group) => (
              <tr key={group.id} aria-rowindex={1}>
                {group.headers.map((header, index) => {
                  const direction = header.column.getIsSorted();
                  const right = header.column.columnDef.meta?.align === 'right';
                  const content = flexRender(header.column.columnDef.header, header.getContext());
                  return (
                    <th
                      key={header.id}
                      data-column={header.id}
                      style={spare(index)}
                      scope="col"
                      aria-sort={direction === 'asc' ? 'ascending' : direction === 'desc' ? 'descending' : undefined}
                      className={cn(cell, 'sticky top-0 z-20 bg-surface px-0 font-medium text-text-2', index === 0 && 'left-0 z-30', fitContent && 'whitespace-nowrap')}
                    >
                      {header.column.getCanSort() ? (
                        <Button
                          variant="ghost"
                          onClick={header.column.getToggleSortingHandler()}
                          className={cn('h-6 w-full gap-1 px-2 text-xs', right ? 'justify-end' : 'justify-start', fitContent && cn('gap-0 pr-0', fitPad(index, header.column.columnDef.meta?.tight)))}
                          data-testid={header.column.columnDef.meta?.headerTestId}
                        >
                          <span className={fitContent ? undefined : 'truncate'}>{content}</span>
                          {direction === 'asc' && <ArrowUp size={16} strokeWidth={1.5} aria-hidden="true" />}
                          {direction === 'desc' && <ArrowDown size={16} strokeWidth={1.5} aria-hidden="true" />}
                        </Button>
                      ) : (
                        <span className={cn('block truncate', fitContent ? fitPad(index, header.column.columnDef.meta?.tight) : 'px-4', right && 'text-right')}>{content}</span>
                      )}
                    </th>
                  );
                })}
                {actions && <th data-actions scope="col" className={cn(cell, 'sticky right-0 top-0 z-30 bg-surface', fitContent && 'w-px px-0')}><span className="sr-only">Actions</span></th>}
              </tr>
            ))}
          </thead>
          {loading && rows.length === 0 ? (
            <tbody aria-hidden="true">
              {Array.from({ length: 5 }, (_, i) => (
                <tr key={i}>
                  {Array.from({ length: columnCount }, (_, j) => <td key={j} className={cell}><span className="block h-3 rounded bg-surface-2" /></td>)}
                </tr>
              ))}
            </tbody>
          ) : (
            <>
              {before > 0 && <tbody aria-hidden="true"><tr><td colSpan={columnCount} style={{ height: before }} /></tr></tbody>}
              {items.map((item) => {
                const row = sorted[item.index];
                if (!row) return null;
                const active = item.index === activeIndex;
                const extra = detail?.(row.original);
                return (
                  <tbody key={row.id} data-index={item.index} ref={virtualizer.measureElement}>
                    <tr
                      ref={(element) => {
                        if (element) rowElements.current.set(row.id, element);
                        else rowElements.current.delete(row.id);
                      }}
                      tabIndex={active ? 0 : -1}
                      aria-rowindex={item.index + 2}
                      onFocus={() => setActiveKey(row.id)}
                      onKeyDown={(event) => onKeyDown(event, row, item.index)}
                      onDoubleClick={() => onActivate?.(row.original)}
                      onClick={onRowClick ? (event) => onClick(event, row) : undefined}
                      aria-selected={selected ? selected(row.original) : undefined}
                      className={cn('data-grid-row group hover:bg-surface-2 focus-within:bg-surface-2', onRowClick && 'cursor-pointer', selected?.(row.original) && 'bg-surface-2')}
                      data-testid={typeof rowTestId === 'function' ? rowTestId(row.original) : rowTestId}
                      {...rowAttributes?.(row.original)}
                    >
                      <RowTabIndex.Provider value={active ? 0 : -1}>
                        {row.getVisibleCells().map((c, index) => (
                          <td
                            key={c.id}
                            style={spare(index)}
                            className={cn(cell, fitContent ? cn('whitespace-nowrap pr-0', fitPad(index, c.column.columnDef.meta?.tight)) : 'truncate', extra && 'border-b-0', c.column.columnDef.meta?.align === 'right' && 'text-right', index === 0 && cn('sticky left-0 z-10', pinnedCell, selected?.(row.original) && 'bg-surface-2'))}
                          >
                            {flexRender(c.column.columnDef.cell, c.getContext())}
                          </td>
                        ))}
                      </RowTabIndex.Provider>
                      {actions && (
                        <td className={cn(cell, 'sticky right-0 z-10', pinnedCell, extra && 'border-b-0', fitContent && 'w-px px-0', selected?.(row.original) && 'bg-surface-2')}>
                          <span className="flex justify-end gap-1">
                            {actions(row.original).map((action) => (
                              <Button
                                key={action.id}
                                variant="ghost"
                                size={fitContent ? 'tile' : 'row'}
                                tabIndex={active ? 0 : -1}
                                disabled={action.disabled}
                                aria-label={action.label}
                                title={action.reason ?? action.label}
                                onClick={action.onSelect}
                                onDoubleClick={(event) => event.stopPropagation()}
                                className={action.destructive ? 'text-danger hover:text-danger' : undefined}
                                data-testid={action.testId}
                              >
                                {action.icon}
                              </Button>
                            ))}
                          </span>
                        </td>
                      )}
                    </tr>
                    {extra && (
                      <tr>
                        <td colSpan={columnCount} className="border-b border-border p-0">
                          {/* Stays in view, and wraps, however far the grid is scrolled sideways. */}
                          <div className="sticky left-0 whitespace-normal px-2 pb-1 text-text-2" style={{ width: viewport.width || undefined }}>{extra}</div>
                        </td>
                      </tr>
                    )}
                  </tbody>
                );
              })}
              {after > 0 && <tbody aria-hidden="true"><tr><td colSpan={columnCount} style={{ height: after }} /></tr></tbody>}
            </>
          )}
        </table>
      </div>
    </div>
  );
}
