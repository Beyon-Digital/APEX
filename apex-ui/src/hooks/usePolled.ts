import { useCallback, useEffect, useRef, useState } from 'react';
import { useArtifactStore } from '../stores/artifactStore';

export interface Polled<T> {
  /** `null` until read once. What was read stays when a later read fails. */
  data: T | null;
  /** Why the latest read failed. */
  error: string | null;
  /** When `data` was read. */
  readAt: number | null;
  refresh: () => Promise<void>;
}

const message = (err: unknown) => (err instanceof Error ? err.message : String(err));

/**
 * One thing the app reports: read now, every `everyMs`, and whenever something is recorded.
 * `read` must be stable and must throw when the answer is not what was asked for.
 */
export function usePolled<T>(read: () => Promise<T>, everyMs: number, onData?: (data: T) => void): Polled<T> {
  const [state, setState] = useState<{ data: T | null; error: string | null; readAt: number | null }>({ data: null, error: null, readAt: null });
  // A slow read must not overwrite a newer one.
  const asked = useRef(0);
  const answered = useRef(0);
  const keep = useRef(onData);
  keep.current = onData;
  const refresh = useCallback(async () => {
    const mine = ++asked.current;
    try {
      const data = await read();
      if (mine < answered.current) return;
      answered.current = mine;
      keep.current?.(data);
      setState({ data, error: null, readAt: Date.now() });
    } catch (err) {
      if (mine < answered.current) return;
      answered.current = mine;
      setState((previous) => ({ ...previous, error: message(err) }));
    }
  }, [read]);
  const changes = useArtifactStore((s) => s.activityVersion);
  useEffect(() => { void refresh(); }, [refresh, changes]);
  useEffect(() => {
    const timer = setInterval(() => void refresh(), everyMs);
    return () => clearInterval(timer);
  }, [refresh, everyMs]);
  return { ...state, refresh };
}
