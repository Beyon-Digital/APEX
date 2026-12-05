import { create } from 'zustand';
import { persist } from 'zustand/middleware';
import type { AlertDto } from '../lib/types';
import { useUiStore } from './uiStore';
import { useWorkspaceStore } from './workspaceStore';

export interface FiredAlert {
  id: string;
  ruleId: string;
  message: string;
  severity: string;
  /** When this window received it; the event carries no time of its own. */
  at: string;
}

const KEEP = 500;

export type AlertsView = 'rules' | 'history';

interface AlertHistoryState {
  /** Newest first. */
  entries: FiredAlert[];
  view: AlertsView;
  record: (alert: AlertDto) => void;
  clear: () => void;
  setView: (view: AlertsView) => void;
  /** Put the history on screen, wherever the current view keeps alerts. */
  reveal: () => void;
}

/** The alerts that fired. The app keeps no record of them, so this window does. */
export const useAlertHistoryStore = create<AlertHistoryState>()(
  persist(
    (set) => ({
      entries: [],
      view: 'rules',
      record: (alert) => set((state) => ({
        entries: [{ id: crypto.randomUUID(), ruleId: alert.rule_id, message: alert.message, severity: alert.severity, at: new Date().toISOString() }, ...state.entries].slice(0, KEEP),
      })),
      clear: () => set({ entries: [] }),
      setView: (view) => set({ view }),
      reveal: () => {
        set({ view: 'history' });
        useUiStore.getState().closeSettings();
        const workspace = useWorkspaceStore.getState();
        if (workspace.viewMode === 'tiles') workspace.ensureTile('alerts');
        else workspace.setCommandTab('chart');
      },
    }),
    { name: 'apex.alert-history', partialize: (state) => ({ entries: state.entries }) },
  ),
);
