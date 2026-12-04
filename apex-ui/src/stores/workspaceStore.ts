import { create } from 'zustand';
import { persist } from 'zustand/middleware';
import {
  AREA_DEFAULTS,
  COLLAPSED_H,
  PANEL_DEFS,
  PRESETS,
  normalizeTiles,
  panelMin,
  placeTile,
  type PanelId,
  type TileItem,
} from '../components/workspace/panels';
import type { AreaId } from '../components/workspace/areas';
import { VALID_TABS, type CenterTab } from '../components/workspace/workspaceTabs';

const AREA_IDS: AreaId[] = ['trade', 'research', 'build', 'run', 'monitor'];

interface WorkspaceLayout {
  name: string;
  config: Record<string, unknown>;
  timestamp: number;
}

interface WorkspaceState {
  layouts: WorkspaceLayout[];
  currentLayout: string | null;
  /** Symbol requested by CommandBar — Workspace picks this up */
  commandSymbol: string | null;
  /** Tab requested by CommandBar — Workspace picks this up */
  commandTab: string | null;
  /** "tiles" shows a draggable multi-panel grid; "focus" shows one panel at a time. */
  viewMode: 'tiles' | 'focus';
  /** The live layout: that of `area`. */
  tiles: TileItem[];
  /** The sidebar area on screen. */
  area: AreaId;
  /** The layouts of the other areas, as they were left. */
  parked: Partial<Record<AreaId, TileItem[]>>;
  /** The section last opened, so a restart lands where you were. */
  lastTab: CenterTab;
  /** Swap to another area's layout. The Copilot, if open, comes along. */
  showArea: (area: AreaId) => void;
  setLastTab: (tab: CenterTab) => void;
  /** Put an area's layout back as it was. */
  restoreTiles: (area: AreaId, tiles: TileItem[]) => void;
  /** Panel the user just asked for (tab click / command); the grid highlights it. */
  highlightedTile: PanelId | null;
  /** Tile currently filling the whole workspace. Never persisted: a reload restores the grid. */
  maximizedTile: PanelId | null;
  setViewMode: (mode: 'tiles' | 'focus') => void;
  setTiles: (tiles: TileItem[]) => void;
  applyPreset: (name: string) => void;
  ensureTile: (id: PanelId) => void;
  removeTile: (id: PanelId) => void;
  setHighlightedTile: (id: PanelId | null) => void;
  /** Collapse a tile to its header, remembering its height; expanding restores that height. */
  setTileCollapsed: (id: PanelId, collapsed: boolean) => void;
  setMaximizedTile: (id: PanelId | null) => void;
  /** Focus mode: the Copilot docks as a side panel next to the focused panel. */
  copilotSideOpen: boolean;
  copilotSideWidth: number;
  setCopilotSideOpen: (open: boolean) => void;
  setCopilotSideWidth: (width: number) => void;
  /** Show the Copilot if hidden, hide it if shown: a tile in tiles mode, the side panel in focus mode. */
  toggleCopilot: () => void;
  /** Make sure the Copilot is visible (never hides it). */
  showCopilot: () => void;
  saveLayout: (name: string, config: Record<string, unknown>) => void;
  loadLayout: (name: string) => WorkspaceLayout | undefined;
  deleteLayout: (name: string) => void;
  getLayouts: () => WorkspaceLayout[];
  setCommandSymbol: (symbol: string | null) => void;
  setCommandTab: (tab: string | null) => void;
}

function expandTile(tiles: TileItem[], id: PanelId): TileItem[] {
  const fallback = PANEL_DEFS.find((p) => p.id === id)?.h ?? 10;
  return tiles.map((t) => {
    if (t.i !== id) return t;
    const { collapsed: _c, prevH, ...rest } = t;
    return { ...rest, h: Math.max(panelMin(id).minH, prevH ?? fallback) };
  });
}

export const useWorkspaceStore = create<WorkspaceState>()(
  persist(
    (set, get) => ({
      layouts: [],
      currentLayout: null,
      commandSymbol: null,
      commandTab: null,
      viewMode: 'tiles',
      tiles: PRESETS.trading.tiles,
      area: 'trade',
      parked: {},
      lastTab: 'chart',
      highlightedTile: null,
      maximizedTile: null,
      copilotSideOpen: false,
      copilotSideWidth: 420,

      setViewMode: (mode) => set({ viewMode: mode, maximizedTile: null }),
      showArea: (area) => {
        const state = get();
        if (area === state.area) return;
        let tiles = (state.parked[area] ?? AREA_DEFAULTS[area]).map((t) => ({ ...t }));
        const copilot = state.tiles.some((t) => t.i === 'copilot');
        if (!copilot) tiles = tiles.filter((t) => t.i !== 'copilot');
        else if (!tiles.some((t) => t.i === 'copilot')) tiles = [...tiles, placeTile(tiles, 'copilot')];
        const parked = { ...state.parked, [state.area]: state.tiles };
        delete parked[area];
        set({ area, tiles, parked, maximizedTile: null, highlightedTile: null });
      },
      setLastTab: (lastTab) => set({ lastTab }),
      restoreTiles: (area, tiles) => {
        const restored = normalizeTiles(tiles);
        if (area === get().area) set({ tiles: restored, maximizedTile: null });
        else set((state) => ({ parked: { ...state.parked, [area]: restored } }));
      },
      // Every entry point (grid, presets, loaded layouts) goes through normalizeTiles so a layout
      // saved before minimum sizes or collapse existed is clamped, not lost.
      setTiles: (tiles) => set({ tiles: normalizeTiles(tiles) }),
      applyPreset: (name) => {
        const preset = PRESETS[name];
        if (preset) set({ tiles: preset.tiles.map((t) => ({ ...t })), maximizedTile: null });
      },
      ensureTile: (id) => {
        set((state) => {
          const maximizedTile = state.maximizedTile === id ? id : null;
          const existing = state.tiles.find((t) => t.i === id);
          if (!existing) return { tiles: [...state.tiles, placeTile(state.tiles, id)], highlightedTile: id, maximizedTile };
          // Asking for a collapsed panel opens it.
          const tiles = existing.collapsed ? expandTile(state.tiles, id) : state.tiles;
          return { tiles, highlightedTile: id, maximizedTile };
        });
      },
      removeTile: (id) =>
        set((state) => ({
          tiles: state.tiles.filter((t) => t.i !== id),
          maximizedTile: state.maximizedTile === id ? null : state.maximizedTile,
        })),
      setHighlightedTile: (id) => set({ highlightedTile: id }),
      setTileCollapsed: (id, collapsed) =>
        set((state) => {
          const tile = state.tiles.find((t) => t.i === id);
          if (!tile || Boolean(tile.collapsed) === collapsed) return {};
          if (!collapsed) return { tiles: expandTile(state.tiles, id) };
          return {
            tiles: state.tiles.map((t) => (t.i === id ? { ...t, collapsed: true, prevH: t.h, h: COLLAPSED_H } : t)),
          };
        }),
      setMaximizedTile: (id) => set((state) => ({ maximizedTile: id && state.tiles.some((t) => t.i === id) ? id : null })),
      setCopilotSideOpen: (open) => set({ copilotSideOpen: open }),
      setCopilotSideWidth: (width) => set({ copilotSideWidth: Math.round(Math.min(900, Math.max(280, width))) }),
      toggleCopilot: () => {
        const { viewMode, tiles, copilotSideOpen } = get();
        if (viewMode === 'focus') {
          set({ copilotSideOpen: !copilotSideOpen });
        } else if (tiles.some((t) => t.i === 'copilot')) {
          get().removeTile('copilot');
        } else {
          get().ensureTile('copilot');
        }
      },
      showCopilot: () => {
        if (get().viewMode === 'focus') set({ copilotSideOpen: true });
        else get().ensureTile('copilot');
      },

      saveLayout: (name: string, config: Record<string, unknown>) => {
        set((state) => {
          const existingIndex = state.layouts.findIndex((l) => l.name === name);
          const newLayout: WorkspaceLayout = {
            name,
            config,
            timestamp: Date.now(),
          };

          if (existingIndex >= 0) {
            const updatedLayouts = [...state.layouts];
            updatedLayouts[existingIndex] = newLayout;
            return { layouts: updatedLayouts, currentLayout: name };
          }

          return {
            layouts: [...state.layouts, newLayout],
            currentLayout: name,
          };
        });
      },

      loadLayout: (name: string) => {
        const layout = get().layouts.find((l) => l.name === name);
        if (layout) {
          set({ currentLayout: name });
        }
        return layout;
      },

      deleteLayout: (name: string) => {
        set((state) => ({
          layouts: state.layouts.filter((l) => l.name !== name),
          currentLayout: state.currentLayout === name ? null : state.currentLayout,
        }));
      },

      getLayouts: () => get().layouts,

      setCommandSymbol: (symbol) => set({ commandSymbol: symbol }),
      setCommandTab: (tab) => set({ commandTab: tab }),
    }),
    {
      name: 'workspace-storage',
      partialize: (state) => ({
        layouts: state.layouts,
        currentLayout: state.currentLayout,
        viewMode: state.viewMode,
        tiles: state.tiles,
        area: state.area,
        parked: state.parked,
        lastTab: state.lastTab,
        copilotSideOpen: state.copilotSideOpen,
        copilotSideWidth: state.copilotSideWidth,
      }),
      merge: (persisted, current) => {
        const p = (persisted ?? {}) as Partial<WorkspaceState>;
        let tiles = current.tiles;
        if (Array.isArray(p.tiles)) {
          const normalized = normalizeTiles(p.tiles);
          // An all-malformed saved layout falls back to the default rather than an empty workspace.
          tiles = normalized.length > 0 || p.tiles.length === 0 ? normalized : current.tiles;
        }
        // Layouts saved before areas existed have no area: they are the Trade layout.
        const area = AREA_IDS.includes(p.area as AreaId) ? (p.area as AreaId) : 'trade';
        const parked: Partial<Record<AreaId, TileItem[]>> = {};
        for (const id of AREA_IDS) {
          const saved = p.parked?.[id];
          if (id !== area && Array.isArray(saved)) parked[id] = normalizeTiles(saved);
        }
        const lastTab = (VALID_TABS as readonly string[]).includes(p.lastTab ?? '') ? (p.lastTab as CenterTab) : 'chart';
        return { ...current, ...p, tiles, area, parked, lastTab, maximizedTile: null };
      },
    }
  )
);
