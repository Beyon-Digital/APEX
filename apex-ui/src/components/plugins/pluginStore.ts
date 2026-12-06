import { create } from 'zustand';
import { listAdapterCapabilities, listPlugins } from '../../lib/tauri';
import type { PluginListDto } from '../../lib/types';
import { useCapabilityStore } from '../../stores/capabilityStore';

interface PluginsState {
  /** The last list read; null until the first answer. */
  list: PluginListDto | null;
  error: string | null;
  /** Goes up with every change made here, for views that list feeds. */
  revision: number;
  load: () => Promise<void>;
  /** After installing, enabling, removing or resetting: read the plugins and adapters again. */
  changed: () => Promise<void>;
}

/** The installed data plugins, read from the app. */
export const usePluginStore = create<PluginsState>((set, get) => ({
  list: null,
  error: null,
  revision: 0,
  load: async () => {
    try {
      const list = await listPlugins();
      if (!Array.isArray(list?.plugins)) throw new Error('The app did not list its plugins.');
      set({ list, error: null });
    } catch (err) {
      set({ error: err instanceof Error ? err.message : String(err) });
    }
  },
  changed: async () => {
    await get().load();
    set((state) => ({ revision: state.revision + 1 }));
    // Quietly: panels that use the capabilities must not fall back to their loading state.
    try {
      const capabilities = await listAdapterCapabilities();
      if (Array.isArray(capabilities)) useCapabilityStore.setState({ status: 'ready', capabilities, error: null });
    } catch {
      // The list held is still true of everything but the plugin just changed.
    }
  },
}));
