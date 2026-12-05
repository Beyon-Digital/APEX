import { sideLabel } from '../../lib/orders';
import type { AutomationDto, PositionDto } from '../../lib/types';

export type PositionState = 'long' | 'short' | 'flat';

const signed = (position: PositionDto) =>
  position.quantity < 0 || sideLabel(position.side) === 'Sell' || position.side.toLowerCase() === 'short'
    ? -Math.abs(position.quantity) : Math.abs(position.quantity);

/**
 * Where an automation stands in its symbol, from the positions the app already holds, added up
 * across products as the automation itself reads them.
 * Null when it cannot be known: positions are for the active broker, so another broker's symbol may simply be missing.
 */
export function positionState(rule: Pick<AutomationDto, 'symbol' | 'broker_id'>, positions: PositionDto[], activeBrokerId: string): PositionState | null {
  const symbol = rule.symbol.toUpperCase();
  const rows = positions.filter((p) => p.symbol.toUpperCase() === symbol && (!p.broker_id || p.broker_id === rule.broker_id) && p.quantity !== 0);
  if (rows.length > 0) {
    const net = rows.reduce((total, p) => total + signed(p), 0);
    return net > 0 ? 'long' : net < 0 ? 'short' : 'flat';
  }
  return rule.broker_id === activeBrokerId ? 'flat' : null;
}
