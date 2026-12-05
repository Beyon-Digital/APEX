import { useCallback, useEffect, useRef, useState } from 'react';
import { listAutomations, listStrategySessionDetails } from '../lib/tauri';
import type { AutomationDto, StrategySessionInfoDto } from '../lib/types';
import { useArtifactStore } from '../stores/artifactStore';

const POLL_MS = 3000;

interface Source<T> {
  /** `null` until read once. */
  rows: T[] | null;
  /** Why the latest read failed. Rows already read stay. */
  error: string | null;
}

const message = (err: unknown) => (err instanceof Error ? err.message : String(err));

function useSource<T>(read: () => Promise<T[]>, what: string) {
  const [source, setSource] = useState<Source<T>>({ rows: null, error: null });
  // A slow read must not overwrite a newer one.
  const asked = useRef(0);
  const answered = useRef(0);
  const refresh = useCallback(async () => {
    const mine = ++asked.current;
    let next: (previous: Source<T>) => Source<T>;
    try {
      const rows = await read();
      if (!Array.isArray(rows)) throw new Error(`The app did not list ${what}.`);
      next = () => ({ rows, error: null });
    } catch (err) {
      next = (previous) => ({ ...previous, error: `${what[0].toUpperCase()}${what.slice(1)}: ${message(err)}` });
    }
    if (mine < answered.current) return;
    answered.current = mine;
    setSource(next);
  }, [read, what]);
  return { ...source, refresh };
}

/** Strategy sessions and automations, read every few seconds and when something is recorded. */
export function useRunSources() {
  const sessions = useSource<StrategySessionInfoDto>(listStrategySessionDetails, 'strategy sessions');
  const rules = useSource<AutomationDto>(listAutomations, 'automations');
  const activity = useArtifactStore((s) => s.activityVersion);
  const automationVersion = useArtifactStore((s) => s.versions.automation);
  const { refresh: readSessions } = sessions;
  const { refresh: readRules } = rules;
  const refresh = useCallback(async () => { await Promise.all([readSessions(), readRules()]); }, [readSessions, readRules]);

  useEffect(() => { void refresh(); }, [refresh, activity, automationVersion]);
  useEffect(() => {
    const timer = setInterval(() => void refresh(), POLL_MS);
    return () => clearInterval(timer);
  }, [refresh]);

  const error = [sessions.error, rules.error].filter(Boolean).join('. ') || null;
  return {
    sessions: sessions.rows ?? [],
    rules: rules.rows ?? [],
    /** Something has not answered yet, one way or the other. */
    loading: (sessions.rows === null && !sessions.error) || (rules.rows === null && !rules.error),
    error,
    refresh,
  };
}
