import { formatQuantity } from './format';
import { orderTypeLabel, sideLabel } from './orders';
import type { BrokerAccess } from './brokerAccess';
import type { NewOrderRequestDto, OrderFieldDto } from './types';

/** The extra inputs a broker's orders take, each filling the request field it names. */
export const orderFields = (access: BrokerAccess): OrderFieldDto[] => access.adapter?.execution?.order_fields ?? [];

export function buildOrder(
  base: Omit<NewOrderRequestDto, 'tag' | 'product'>,
  fields: OrderFieldDto[],
  chosen: Record<string, string>,
): NewOrderRequestDto {
  const extra = Object.fromEntries(fields.map((field) => [field.key, chosen[field.key]]));
  return { ...base, tag: null, product: null, ...extra };
}

/** One line saying what an order does: "Sell 10 AAPL at market". */
export function describeOrder(order: NewOrderRequestDto): string {
  const how = order.order_type === 'market' ? 'at market' : `, ${orderTypeLabel(order.order_type).toLowerCase()} order`;
  return `${sideLabel(order.side)} ${formatQuantity(order.quantity)} ${order.symbol}${how.startsWith(',') ? '' : ' '}${how}`;
}

/** A live broker that signs in daily and has not. */
export function sessionBlock(access: BrokerAccess): string | null {
  return access.live && access.connection && !access.connection.authenticated
    ? `${access.name} needs a session token before live orders can be sent.`
    : null;
}
