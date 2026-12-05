import { create } from 'zustand';
import { positionKey } from '../lib/orders';
import type { OrderDto, PositionDto, AccountBalanceDto } from '../lib/types';

interface OrderState {
  openOrders: OrderDto[];
  positions: PositionDto[];
  /** Whether positions have been read at least once. */
  positionsRead: boolean;
  /** Why the last read of positions failed, until one succeeds. */
  positionsError: string | null;
  accountBalance: AccountBalanceDto | null;
  updateOrder: (order: OrderDto) => void;
  setOrders: (orders: OrderDto[]) => void;
  /** The whole list, as just read. */
  setPositions: (positions: PositionDto[]) => void;
  /** One position from an event. It says nothing about the rest of the list. */
  applyPosition: (position: PositionDto) => void;
  setPositionsError: (message: string) => void;
  setAccountBalance: (balance: AccountBalanceDto) => void;
  clearAccountBalance: () => void;
}

export const useOrderStore = create<OrderState>((set) => ({
  openOrders: [],
  positions: [],
  positionsRead: false,
  positionsError: null,
  accountBalance: null,

  updateOrder: (order: OrderDto) => {
    set((state) => ({
      openOrders: state.openOrders.map((o) =>
        o.id === order.id && o.broker_id === order.broker_id ? order : o
      ),
    }));
  },

  setOrders: (orders: OrderDto[]) => set({ openOrders: orders }),
  setPositions: (positions: PositionDto[]) => set({ positions, positionsRead: true, positionsError: null }),
  applyPosition: (position: PositionDto) => set((state) => {
    const others = state.positions.filter((p) => positionKey(p) !== positionKey(position));
    return { positions: position.quantity === 0 ? others : [...others, position] };
  }),
  setPositionsError: (positionsError: string) => set({ positionsError }),
  setAccountBalance: (balance: AccountBalanceDto) => set({ accountBalance: balance }),
  clearAccountBalance: () => set({ accountBalance: null }),
}));
