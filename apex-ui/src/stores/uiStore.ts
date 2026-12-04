import { create } from 'zustand';
import type { SettingsTab } from '../components/workspace/settingsSections';

const COLLAPSED_KEY = 'apex.sidebar.collapsed';
/** Below this width the sidebar starts collapsed, to leave the panels room. */
const ROOMY_PX = 1280;

function initiallyCollapsed(): boolean {
  try {
    const saved = localStorage.getItem(COLLAPSED_KEY);
    if (saved !== null) return saved === 'true';
  } catch {
    // storage unavailable: decide from the width
  }
  return window.innerWidth < ROOMY_PX;
}

export type ShellDialog = 'save-layout' | 'load-layout' | 'settings';

/** Shell state that both the sidebar and the command palette act on. */
interface UiState {
  dialog: ShellDialog | null;
  paletteOpen: boolean;
  openPalette: () => void;
  closePalette: () => void;
  settingsTab: SettingsTab;
  sidebarCollapsed: boolean;
  openDialog: (dialog: ShellDialog) => void;
  closeDialog: () => void;
  /** Open settings, at a section if one is named. */
  openSettings: (tab?: SettingsTab) => void;
  setSettingsTab: (tab: SettingsTab) => void;
  setSidebarCollapsed: (collapsed: boolean) => void;
}

export const useUiStore = create<UiState>((set) => ({
  dialog: null,
  paletteOpen: false,
  openPalette: () => set({ paletteOpen: true }),
  closePalette: () => set({ paletteOpen: false }),
  settingsTab: 'accounts',
  sidebarCollapsed: initiallyCollapsed(),
  openDialog: (dialog) => set({ dialog }),
  closeDialog: () => set({ dialog: null }),
  openSettings: (tab) => set((state) => ({ dialog: 'settings', settingsTab: tab ?? state.settingsTab })),
  setSettingsTab: (settingsTab) => set({ settingsTab }),
  setSidebarCollapsed: (sidebarCollapsed) => {
    try {
      localStorage.setItem(COLLAPSED_KEY, String(sidebarCollapsed));
    } catch {
      // storage unavailable: the choice lasts for this run
    }
    set({ sidebarCollapsed });
  },
}));
