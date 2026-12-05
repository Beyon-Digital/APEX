import type { OrderDto, PositionDto } from './types';

export const orderKey = (order: Pick<OrderDto, 'broker_id' | 'id'>) => `${order.broker_id}:${order.id}`;

/** A broker keeps one position for each symbol and product. */
export const positionKey = (position: Pick<PositionDto, 'broker_id' | 'symbol' | 'product'>) =>
  `${position.broker_id}:${position.symbol}${position.product ? `:${position.product}` : ''}`;

/** Still able to trade, so it can be cancelled. */
export const isWorking = (order: OrderDto) => ['New', 'Pending', 'Open', 'PartiallyFilled'].includes(order.status);

/** A placement whose outcome the broker never confirmed: there is no broker order id to change. */
export const isUnknownOutcome = (order: OrderDto) => order.id.startsWith('unknown-');

const word = (value: string) => value.toLowerCase().replace(/_/g, '');

const STATUS: Record<string, string> = {
  new: 'New', pending: 'Pending', open: 'Open', partiallyfilled: 'Part filled', filled: 'Filled', cancelled: 'Cancelled', rejected: 'Rejected',
};
const TYPE: Record<string, string> = { market: 'Market', limit: 'Limit', stop: 'Stop', stoplimit: 'Stop limit', trailingstop: 'Trailing stop' };

export const statusLabel = (status: string) => STATUS[word(status)] ?? status;
export const orderTypeLabel = (type: string) => TYPE[word(type)] ?? type;
export const sideLabel = (side: string) => (word(side) === 'sell' ? 'Sell' : 'Buy');
export const hasLimitPrice = (type: string) => word(type) === 'limit' || word(type) === 'stoplimit';

/**
 * One row per order from several sources. The newest `updated_at` wins; between equals the later
 * list does, so a slow read can never undo an event that has already arrived.
 */
export function mergeOrders(...lists: Iterable<OrderDto>[]): OrderDto[] {
  const byKey = new Map<string, OrderDto>();
  for (const list of lists) {
    for (const order of list) {
      const key = orderKey(order);
      const held = byKey.get(key);
      if (!held || !(Date.parse(order.updated_at) < Date.parse(held.updated_at))) byKey.set(key, order);
    }
  }
  return [...byKey.values()];
}

export type StatusFilter = 'all' | 'working' | 'filled' | 'cancelled' | 'rejected';

export interface OrderFilters {
  status: StatusFilter;
  symbol: string;
  side: 'all' | 'Buy' | 'Sell';
  broker: string;
  /** Local days as `yyyy-mm-dd`, or empty. */
  from: string;
  to: string;
}

export const NO_FILTERS: OrderFilters = { status: 'all', symbol: '', side: 'all', broker: 'all', from: '', to: '' };

/** Midnight at the start of a local day, `add` days on. */
function localDay(value: string, add = 0): number | null {
  const [year, month, day] = value.split('-').map(Number);
  return year && month && day ? new Date(year, month - 1, day + add).getTime() : null;
}

export function filterOrders(orders: OrderDto[], filters: OrderFilters): OrderDto[] {
  const symbol = filters.symbol.trim().toUpperCase();
  const from = localDay(filters.from);
  const until = localDay(filters.to, 1);
  return orders.filter((order) => {
    if (filters.status === 'working' && !isWorking(order)) return false;
    if (filters.status !== 'all' && filters.status !== 'working' && word(order.status) !== filters.status) return false;
    if (symbol && !order.symbol.toUpperCase().includes(symbol)) return false;
    if (filters.side !== 'all' && sideLabel(order.side) !== filters.side) return false;
    if (filters.broker !== 'all' && order.broker_id !== filters.broker) return false;
    const at = Date.parse(order.created_at);
    if (from !== null && !(at >= from)) return false;
    if (until !== null && !(at < until)) return false;
    return true;
  });
}
