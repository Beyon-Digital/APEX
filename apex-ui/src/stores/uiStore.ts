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

export type ShellDialog = 'save-layout' | 'load-layout';

/** Shell state that both the sidebar and the command palette act on. */
interface UiState {
  dialog: ShellDialog | null;
  paletteOpen: boolean;
  /** Non-zero while the watchlist has been asked to open its add field. */
  addSymbolAsked: number;
  askToAddSymbol: () => void;
  addSymbolOpened: () => void;
  openPalette: () => void;
  closePalette: () => void;
  /** Settings is a page that takes the place of the workspace. */
  settingsOpen: boolean;
  settingsTab: SettingsTab;
  sidebarCollapsed: boolean;
  openDialog: (dialog: ShellDialog) => void;
  closeDialog: () => void;
  /** Show settings, at a section if one is named. */
  openSettings: (tab?: SettingsTab) => void;
  closeSettings: () => void;
  setSettingsTab: (tab: SettingsTab) => void;
  setSidebarCollapsed: (collapsed: boolean) => void;
}

export const useUiStore = create<UiState>((set) => ({
  dialog: null,
  paletteOpen: false,
  addSymbolAsked: 0,
  askToAddSymbol: () => set((state) => ({ addSymbolAsked: state.addSymbolAsked + 1 })),
  addSymbolOpened: () => set({ addSymbolAsked: 0 }),
  openPalette: () => set({ paletteOpen: true }),
  closePalette: () => set({ paletteOpen: false }),
  settingsOpen: false,
  settingsTab: 'accounts',
  sidebarCollapsed: initiallyCollapsed(),
  openDialog: (dialog) => set({ dialog }),
  closeDialog: () => set({ dialog: null }),
  openSettings: (tab) => set((state) => ({ dialog: null, settingsOpen: true, settingsTab: tab ?? state.settingsTab })),
  closeSettings: () => set({ settingsOpen: false }),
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
