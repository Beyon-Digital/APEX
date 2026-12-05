import { getPositions } from './tauri';
import { useOrderStore } from '../stores/orderStore';
import type { PositionDto } from './types';

export const positionKey = (position: Pick<PositionDto, 'broker_id' | 'symbol'>) => `${position.broker_id}:${position.symbol}`;

/** Read positions into the store, keeping what is there and saying why when the read fails. */
export async function refreshPositions(): Promise<void> {
  try {
    const positions = await getPositions();
    if (!Array.isArray(positions)) throw new Error('The app did not list positions.');
    useOrderStore.getState().setPositions(positions);
  } catch (err) {
    useOrderStore.getState().setPositionsError(err instanceof Error ? err.message : String(err));
  }
}
