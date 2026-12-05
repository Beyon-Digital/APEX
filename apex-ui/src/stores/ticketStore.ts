import { create } from 'zustand';
import { useUiStore } from './uiStore';
import { useWorkspaceStore } from './workspaceStore';

interface TicketState {
  /** The ticket should take focus as soon as it is on screen. */
  focusWanted: boolean;
  /** Show the order ticket, wherever the current view keeps it, and focus it. */
  show: () => void;
  focused: () => void;
}

export const useTicketStore = create<TicketState>((set) => ({
  focusWanted: false,
  show: () => {
    useUiStore.getState().closeSettings();
    const workspace = useWorkspaceStore.getState();
    if (workspace.viewMode === 'tiles') workspace.ensureTile('orders');
    else workspace.setCommandTab('chart');
    set({ focusWanted: true });
  },
  focused: () => set({ focusWanted: false }),
}));
