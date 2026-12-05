import React from 'react';
import { RefreshCw, SlidersHorizontal } from 'lucide-react';
import { timeZoneLabel } from '../../lib/format';
import { sideLabel, type OrderFilters, type StatusFilter } from '../../lib/orders';
import { useBlotterStore } from '../../stores/blotterStore';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { Popover, PopoverContent, PopoverTrigger } from '../ui/popover';
import { Select } from '../ui/select';

interface Props {
  /** Brokers an order can be filtered to. */
  brokers: { id: string; name: string }[];
  count: string;
  cancelAllLabel: string;
  canCancelAll: boolean;
  onCancelAll: () => void;
  onRefresh: () => void;
}

/** The filters used most are in the bar; the rest are one press away, so the rows keep their room. */
export const BlotterToolbar: React.FC<Props> = ({ brokers, count, cancelAllLabel, canCancelAll, onCancelAll, onRefresh }) => {
  const { filters, setFilters, clearFilters } = useBlotterStore();
  const zone = timeZoneLabel();
  const hidden = [filters.side !== 'all', filters.broker !== 'all', filters.from, filters.to].filter(Boolean).length;

  return (
    <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-2">
      <h2 className="text-sm font-semibold text-text">Orders</h2>
      <span className="mr-auto text-xs tabular-nums text-text-3" data-testid="blotter-count">{count}</span>
      <Input
        size="compact"
        aria-label="Filter by symbol"
        placeholder="Filter symbol"
        value={filters.symbol}
        onChange={(e) => setFilters({ symbol: e.target.value })}
        className="w-32"
        spellCheck={false}
        data-testid="blotter-filter-symbol"
      />
      <Select size="compact" aria-label="Filter by status" value={filters.status} onChange={(e) => setFilters({ status: e.target.value as StatusFilter })} className="w-auto" data-testid="blotter-filter-status">
        <option value="all">All statuses</option>
        <option value="working">Working</option>
        <option value="filled">Filled</option>
        <option value="cancelled">Cancelled</option>
        <option value="rejected">Rejected</option>
      </Select>
      <Popover>
        <PopoverTrigger asChild>
          <Button size="compact" data-testid="blotter-filters">
            <SlidersHorizontal size={16} strokeWidth={1.5} aria-hidden="true" />
            Filters{hidden > 0 ? ` (${hidden})` : ''}
          </Button>
        </PopoverTrigger>
        <PopoverContent align="end" aria-label="More filters" data-testid="blotter-filter-panel">
          <div className="flex flex-col gap-3">
            <label className="text-sm font-medium">Side
              <Select size="compact" value={filters.side} onChange={(e) => setFilters({ side: e.target.value as OrderFilters['side'] })} className="mt-1" data-testid="blotter-filter-side">
                <option value="all">Buy and sell</option>
                {(['Buy', 'Sell'] as const).map((side) => <option key={side} value={side}>{sideLabel(side)}</option>)}
              </Select>
            </label>
            <label className="text-sm font-medium">Broker
              <Select size="compact" value={filters.broker} onChange={(e) => setFilters({ broker: e.target.value })} className="mt-1" data-testid="blotter-filter-broker">
                <option value="all">All brokers</option>
                {brokers.map((broker) => <option key={broker.id} value={broker.id}>{broker.name}</option>)}
              </Select>
            </label>
            <label className="text-sm font-medium">From date ({zone})
              <Input size="compact" type="date" value={filters.from} max={filters.to || undefined} onChange={(e) => setFilters({ from: e.target.value })} className="mt-1" />
            </label>
            <label className="text-sm font-medium">To date ({zone})
              <Input size="compact" type="date" value={filters.to} min={filters.from || undefined} onChange={(e) => setFilters({ to: e.target.value })} className="mt-1" />
            </label>
            <Button size="compact" variant="ghost" onClick={clearFilters}>Clear filters</Button>
          </div>
        </PopoverContent>
      </Popover>
      <Button size="compact" variant="destructive" disabled={!canCancelAll} onClick={onCancelAll} data-testid="blotter-cancel-all">{cancelAllLabel}</Button>
      <Button size="icon" variant="ghost" onClick={onRefresh} aria-label="Refresh orders" title="Refresh orders" data-testid="blotter-refresh">
        <RefreshCw size={16} strokeWidth={1.5} aria-hidden="true" />
      </Button>
    </div>
  );
};
