import { create } from 'zustand';

/** Whether the "arm live trading" question is on screen. Every arm button asks through here. */
export const useArmStore = create<{ asking: boolean; ask: () => void; close: () => void }>((set) => ({
  asking: false,
  ask: () => set({ asking: true }),
  close: () => set({ asking: false }),
}));
