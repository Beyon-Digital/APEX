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

/** Pages shown in place of the workspace. */
export type ShellPage = 'settings' | 'connections';

export type ConnectionsTab = 'data' | 'orders';

/** A part of a Connections view that a link can ask for. */
export type ConnectionsPart = 'plugins';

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
  /** Settings and Connections are pages that take the place of the workspace. */
  page: ShellPage | null;
  settingsTab: SettingsTab;
  connectionsTab: ConnectionsTab;
  /** The part a link asked for, until the view has shown it. */
  connectionsPart: ConnectionsPart | null;
  sidebarCollapsed: boolean;
  openDialog: (dialog: ShellDialog) => void;
  closeDialog: () => void;
  /** Show settings, at a section if one is named. */
  openSettings: (tab?: SettingsTab) => void;
  /** Show where data comes from and orders go, at a view and a part of it if named. */
  openConnections: (tab?: ConnectionsTab, part?: ConnectionsPart) => void;
  connectionsPartShown: () => void;
  /** Back to the workspace. */
  closePage: () => void;
  setSettingsTab: (tab: SettingsTab) => void;
  setConnectionsTab: (tab: ConnectionsTab) => void;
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
  page: null,
  settingsTab: 'accounts',
  connectionsTab: 'data',
  connectionsPart: null,
  sidebarCollapsed: initiallyCollapsed(),
  openDialog: (dialog) => set({ dialog }),
  closeDialog: () => set({ dialog: null }),
  openSettings: (tab) => set((state) => ({ dialog: null, page: 'settings', settingsTab: tab ?? state.settingsTab })),
  openConnections: (tab, part) => set((state) => ({ dialog: null, page: 'connections', connectionsTab: tab ?? state.connectionsTab, connectionsPart: part ?? null })),
  connectionsPartShown: () => set({ connectionsPart: null }),
  closePage: () => set({ page: null, connectionsPart: null }),
  setSettingsTab: (settingsTab) => set({ settingsTab }),
  setConnectionsTab: (connectionsTab) => set({ connectionsTab }),
  setSidebarCollapsed: (sidebarCollapsed) => {
    try {
      localStorage.setItem(COLLAPSED_KEY, String(sidebarCollapsed));
    } catch {
      // storage unavailable: the choice lasts for this run
    }
    set({ sidebarCollapsed });
  },
}));
