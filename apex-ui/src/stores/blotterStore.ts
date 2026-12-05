import { create } from 'zustand';
import { NO_FILTERS, type OrderFilters } from '../lib/orders';

interface BlotterState {
  filters: OrderFilters;
  setFilters: (patch: Partial<OrderFilters>) => void;
  clearFilters: () => void;
}

/** The blotter's filters, kept while other panels are on screen. */
export const useBlotterStore = create<BlotterState>((set) => ({
  filters: NO_FILTERS,
  setFilters: (patch) => set((state) => ({ filters: { ...state.filters, ...patch } })),
  clearFilters: () => set({ filters: NO_FILTERS }),
}));
