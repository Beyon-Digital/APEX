import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  flexRender, getCoreRowModel, getSortedRowModel, useReactTable,
  type ColumnDef, type Row, type RowData, type SortingState,
} from '@tanstack/react-table';
import { useVirtualizer } from '@tanstack/react-virtual';
import { ArrowDown, ArrowUp, CircleAlert } from 'lucide-react';
import { cn } from '../../lib/cn';
import { Button } from '../ui/button';

declare module '@tanstack/react-table' {
  // eslint-disable-next-line @typescript-eslint/no-unused-vars
  interface ColumnMeta<TData extends RowData, TValue> {
    /** Numbers read from the right. */
    align?: 'right';
    /** Takes whatever width is left over. */
    grow?: boolean;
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
  rowTestId: string;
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
}

/** Market-data rows (design exception 1). The header is the same height. */
const ROW_PX = 28;
const ACTION_PX = 24;

const cell = 'h-7 border-b border-border px-2 py-0 align-middle';
const pinnedCell = 'bg-surface group-hover:bg-surface-2 group-focus-within:bg-surface-2';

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
  actions, actionSlots = 0, onActivate, detail, initialSorting = [],
}: DataGridProps<T>) {
  const [sorting, setSorting] = useState<SortingState>(initialSorting);
  const table = useReactTable({
    data: rows,
    columns,
    state: { sorting },
    onSortingChange: setSorting,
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
    }
  };

  const leaves = table.getAllLeafColumns();
  const actionsWidth = actions ? actionSlots * (ACTION_PX + 4) + 12 : 0;
  const widths = wholeColumns(leaves.map((column) => column.getSize()), viewport.width - actionsWidth);
  const minWidth = widths.reduce((sum, width) => sum + width, actionsWidth);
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
          role="grid"
          aria-label={label}
          aria-busy={loading}
          aria-rowcount={sorted.length + 1}
          className="w-full table-fixed border-separate border-spacing-0 text-xs tabular-nums text-text"
          style={{ minWidth }}
        >
          <colgroup>
            {leaves.map((column, index) => <col key={column.id} style={column.columnDef.meta?.grow ? undefined : { width: widths[index] }} />)}
            {actions && <col style={{ width: actionsWidth }} />}
          </colgroup>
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
                      scope="col"
                      aria-sort={direction === 'asc' ? 'ascending' : direction === 'desc' ? 'descending' : undefined}
                      className={cn(cell, 'sticky top-0 z-20 bg-surface px-0 font-medium text-text-2', index === 0 && 'left-0 z-30')}
                    >
                      {header.column.getCanSort() ? (
                        <Button
                          variant="ghost"
                          onClick={header.column.getToggleSortingHandler()}
                          className={cn('h-6 w-full gap-1 px-2 text-xs', right ? 'justify-end' : 'justify-start')}
                        >
                          <span className="truncate">{content}</span>
                          {direction === 'asc' && <ArrowUp size={16} strokeWidth={1.5} aria-hidden="true" />}
                          {direction === 'desc' && <ArrowDown size={16} strokeWidth={1.5} aria-hidden="true" />}
                        </Button>
                      ) : (
                        <span className={cn('block truncate px-4', right && 'text-right')}>{content}</span>
                      )}
                    </th>
                  );
                })}
                {actions && <th scope="col" className={cn(cell, 'sticky right-0 top-0 z-30 bg-surface')}><span className="sr-only">Actions</span></th>}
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
                      className="data-grid-row group hover:bg-surface-2 focus-within:bg-surface-2"
                      data-testid={rowTestId}
                      {...rowAttributes?.(row.original)}
                    >
                      {row.getVisibleCells().map((c, index) => (
                        <td
                          key={c.id}
                          className={cn(cell, 'truncate', extra && 'border-b-0', c.column.columnDef.meta?.align === 'right' && 'text-right', index === 0 && cn('sticky left-0 z-10', pinnedCell))}
                        >
                          {flexRender(c.column.columnDef.cell, c.getContext())}
                        </td>
                      ))}
                      {actions && (
                        <td className={cn(cell, 'sticky right-0 z-10', pinnedCell, extra && 'border-b-0')}>
                          <span className="flex justify-end gap-1">
                            {actions(row.original).map((action) => (
                              <Button
                                key={action.id}
                                variant="ghost"
                                size="row"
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
