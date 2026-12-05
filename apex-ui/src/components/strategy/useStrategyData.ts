import { useCallback, useEffect, useMemo, useState } from 'react';
import { strategyId } from '../../lib/strategyNames';
import { isRunning } from '../../lib/strategyThread';
import { listStrategySessionDetails, listStrategySessions, strategyRecord } from '../../lib/tauri';
import type { StrategyRecordDto, StrategySessionInfoDto } from '../../lib/types';
import { useArtifactStore } from '../../stores/artifactStore';

const POLL_MS = 2000;

export interface Sessions {
  /** Running and recently finished sessions, as far as the app still holds them. */
  details: StrategySessionInfoDto[];
  /** Sessions the app has running, starting or stopping, each under the path it was started with. */
  active: { path: string; session?: StrategySessionInfoDto }[];
  /** The active session of a strategy, however its path was spelled. */
  activeOf: (path: string) => { path: string; session?: StrategySessionInfoDto } | undefined;
  running: (path: string) => boolean;
}

/** Every strategy session, read every few seconds. */
export function useStrategySessions(): Sessions {
  const [details, setDetails] = useState<StrategySessionInfoDto[]>([]);
  const [keys, setKeys] = useState<string[]>([]);
  useEffect(() => {
    let disposed = false;
    const refresh = async () => {
      try {
        const paths = await listStrategySessions();
        if (!disposed && Array.isArray(paths)) setKeys(paths);
      } catch { /* the last answer stays; a refused rename or delete is still refused by the app */ }
      try {
        const next = await listStrategySessionDetails();
        if (!disposed && Array.isArray(next)) setDetails(next);
      } catch { /* same */ }
    };
    void refresh();
    const timer = setInterval(() => void refresh(), POLL_MS);
    return () => { disposed = true; clearInterval(timer); };
  }, []);
  const active = useMemo(() => {
    const paths = [...new Set([...keys, ...details.filter(isRunning).map((d) => d.path)])];
    return paths.map((path) => ({ path, session: details.find((d) => d.path === path) }));
  }, [keys, details]);
  const activeOf = useCallback((path: string) => active.find((a) => strategyId(a.path) === strategyId(path)), [active]);
  const running = useCallback((path: string) => activeOf(path) !== undefined, [activeOf]);
  return { details, active, activeOf, running };
}

export interface RecordState {
  record: StrategyRecordDto | null;
  error: string | null;
  reload: () => void;
}

/** What is recorded about one strategy; read again whenever something new is recorded. */
export function useStrategyRecord(path: string | null): RecordState {
  const activity = useArtifactStore((s) => s.activityVersion);
  const changed = useArtifactStore((s) => s.versions.strategy);
  const [found, setFound] = useState<{ path: string; record: StrategyRecordDto | null; error: string | null } | null>(null);
  const [tick, setTick] = useState(0);
  const reload = useCallback(() => setTick((t) => t + 1), []);

  useEffect(() => {
    if (!path) return;
    let stale = false;
    strategyRecord(path)
      .then((record) => {
        if (!Array.isArray(record?.versions)) throw new Error('The app did not give the history.');
        if (!stale) setFound({ path, record, error: null });
      })
      .catch((err) => {
        if (!stale) setFound({ path, record: null, error: err instanceof Error ? err.message : String(err) });
      });
    return () => { stale = true; };
  }, [path, activity, changed, tick]);

  // Another strategy's record is never shown while this one's is being read.
  const mine = found && found.path === path ? found : null;
  return { record: mine?.record ?? null, error: mine?.error ?? null, reload };
}
