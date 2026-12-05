import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { listActivity } from '../../lib/tauri';
import type { ActivityDto } from '../../lib/types';
import { useArtifactStore } from '../../stores/artifactStore';
import { FETCH_LIMIT, inControlGroup } from './activityUtils';

export const DATE_PRESETS = [
  { id: 'all', label: 'All time', ms: 0 },
  { id: 'hour', label: 'Last hour', ms: 3600_000 },
  { id: 'day', label: 'Last 24 hours', ms: 86_400_000 },
  { id: 'week', label: 'Last 7 days', ms: 7 * 86_400_000 },
];

const NO_FILTERS = { kind: '', actor: '', status: '', group: '', query: '', preset: 'all', target: '' };
export const entriesText = (n: number) => `${n} entr${n === 1 ? 'y' : 'ies'}`;

/** The log, the filters on it and which entries are open. Held by the panel, so changing views keeps them. */
export function useActivityLog() {
  const version = useArtifactStore((s) => s.activityVersion);
  const [entries, setEntries] = useState<ActivityDto[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [filters, setFilters] = useState(NO_FILTERS);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  // A slow read must not overwrite a newer one.
  const asked = useRef(0);

  const load = useCallback(async () => {
    const mine = ++asked.current;
    try {
      const list = await listActivity({ limit: FETCH_LIMIT });
      if (!Array.isArray(list)) throw new Error('The app did not list activity.');
      if (mine !== asked.current) return;
      setEntries(list);
      setError(null);
      setLoaded(true);
    } catch (e) {
      if (mine === asked.current) setError(e instanceof Error ? e.message : String(e));
    }
  }, []);

  useEffect(() => { void load(); }, [load, version]);

  const filtered = useMemo(() => {
    const q = filters.query.trim().toLowerCase();
    const span = DATE_PRESETS.find((p) => p.id === filters.preset)?.ms ?? 0;
    const cutoff = span ? Date.now() - span : 0;
    return entries.filter((a) =>
      (!filters.kind || a.kind === filters.kind)
      && (!filters.actor || a.actor === filters.actor)
      && (!filters.status || (filters.status === 'ok' ? a.ok : !a.ok))
      && inControlGroup(a.action, filters.group)
      && (!filters.target || a.target_id === filters.target)
      && (!cutoff || Date.parse(a.ts) >= cutoff)
      && (!q || `${a.summary} ${a.action} ${a.target_id} ${a.details ?? ''}`.toLowerCase().includes(q)));
  }, [entries, filters]);

  const set = useCallback((patch: Partial<typeof NO_FILTERS>) => setFilters((current) => ({ ...current, ...patch })), []);
  return {
    entries, loaded, error, load, filtered, filters, set,
    filtersActive: (Object.keys(NO_FILTERS) as (keyof typeof NO_FILTERS)[]).some((key) => filters[key] !== NO_FILTERS[key]),
    clear: useCallback(() => setFilters(NO_FILTERS), []),
    expanded,
    toggle: useCallback((id: string) => setExpanded((x) => ({ ...x, [id]: !x[id] })), []),
  };
}

export type ActivityLogState = ReturnType<typeof useActivityLog>;
