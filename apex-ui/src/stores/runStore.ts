import { create } from 'zustand';

export type RunModeFilter = 'all' | 'live' | 'paper';
export type RunShowFilter = 'all' | 'active';

interface RunState {
  mode: RunModeFilter;
  show: RunShowFilter;
  /** When rules were last switched on from this window. */
  switchedOnAt: Record<string, number>;
  setMode: (mode: RunModeFilter) => void;
  setShow: (show: RunShowFilter) => void;
  noteSwitchedOn: (id: string) => void;
}

/** Choices made in the Run area, kept while you look elsewhere. */
export const useRunStore = create<RunState>((set) => ({
  mode: 'all',
  show: 'all',
  switchedOnAt: {},
  setMode: (mode) => set({ mode }),
  setShow: (show) => set({ show }),
  noteSwitchedOn: (id) => set((state) => ({ switchedOnAt: { ...state.switchedOnAt, [id]: Date.now() } })),
}));
