import { create } from 'zustand';
import { persist } from 'zustand/middleware';

/**
 * The first-run checklist: whether it is shown, and the two things only this window knows (that you
 * chose to stay on paper, and that you have opened Trade). Everything else it shows is asked of the app.
 */
interface SetupState {
  /** `unseen` until a first run shows it, or someone asks for it. */
  visibility: 'unseen' | 'open' | 'dismissed';
  /** `null` until chosen: then a short window starts folded. */
  collapsed: boolean | null;
  paperChosen: boolean;
  tradeOpened: boolean;
  /** Raised when it is asked for by hand, so that focus goes to it. */
  asked: number;
  /** A first run: show it, unless it has been seen. */
  offer: () => void;
  show: () => void;
  answered: () => void;
  dismiss: () => void;
  setCollapsed: (collapsed: boolean) => void;
  choosePaper: () => void;
  noteTradeOpened: () => void;
}

export const useSetupStore = create<SetupState>()(
  persist(
    (set) => ({
      visibility: 'unseen',
      collapsed: null,
      paperChosen: false,
      tradeOpened: false,
      asked: 0,
      offer: () => set((s) => (s.visibility === 'unseen' ? { visibility: 'open' } : s)),
      show: () => set((s) => ({ visibility: 'open', collapsed: false, asked: s.asked + 1 })),
      answered: () => set({ asked: 0 }),
      dismiss: () => set({ visibility: 'dismissed' }),
      setCollapsed: (collapsed) => set({ collapsed }),
      choosePaper: () => set({ paperChosen: true }),
      noteTradeOpened: () => set((s) => (s.tradeOpened ? s : { tradeOpened: true })),
    }),
    {
      name: 'setup-storage',
      partialize: (s) => ({ visibility: s.visibility, collapsed: s.collapsed, paperChosen: s.paperChosen, tradeOpened: s.tradeOpened }),
    },
  ),
);
