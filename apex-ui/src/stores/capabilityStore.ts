import { useEffect } from 'react';
import { create } from 'zustand';
import { listAdapterCapabilities } from '../lib/tauri';
import type { AdapterCapabilities } from '../lib/types';

interface CapabilityState {
  status: 'idle' | 'loading' | 'ready' | 'error';
  capabilities: AdapterCapabilities[];
  error: string | null;
  load: () => Promise<void>;
}

/** What each adapter can do, asked of the app once. Nothing in the UI keeps its own list. */
export const useCapabilityStore = create<CapabilityState>((set, get) => ({
  status: 'idle',
  capabilities: [],
  error: null,
  load: async () => {
    if (get().status === 'loading') return;
    set({ status: 'loading', error: null });
    try {
      const capabilities = await listAdapterCapabilities();
      if (!Array.isArray(capabilities)) throw new Error('The app did not list its adapters.');
      set({ status: 'ready', capabilities });
    } catch (err) {
      set({ status: 'error', error: err instanceof Error ? err.message : String(err) });
    }
  },
}));

/** The capabilities, read on first use. After a failure they are only read again on request. */
export function useCapabilities() {
  const state = useCapabilityStore();
  useEffect(() => {
    if (useCapabilityStore.getState().status === 'idle') void useCapabilityStore.getState().load();
  }, []);
  return state;
}
