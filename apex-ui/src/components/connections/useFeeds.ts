import { useCallback } from 'react';
import { usePolled } from '../../hooks/usePolled';
import { getSymbolFeeds, getSystemHealth } from '../../lib/tauri';
import type { AdapterHealthDto, SymbolFeedDto } from '../../lib/types';

const POLL_MS = 5000;
/** The most symbols one `get_symbol_feeds` takes. */
const CHUNK = 200;
/** Asked about when nothing is watched, only to learn which sources are connected. */
const PROBE = ['AAPL', 'RELIANCE.NS'];

/** The feeds of the watched symbols and each adapter's health, kept current. */
export function useFeeds(watched: string[]) {
  const read = useCallback(async () => {
    const symbols = watched.length > 0 ? watched : PROBE;
    const chunks = Array.from({ length: Math.ceil(symbols.length / CHUNK) }, (_, i) => symbols.slice(i * CHUNK, (i + 1) * CHUNK));
    const [answers, health] = await Promise.all([
      Promise.all(chunks.map((chunk) => getSymbolFeeds(chunk))),
      getSystemHealth().then((h): AdapterHealthDto[] | null => (Array.isArray(h?.adapters) ? h.adapters : null)).catch(() => null),
    ]);
    if (!answers.every(Array.isArray)) throw new Error('The app did not list its data sources.');
    return { feeds: answers.flat() as SymbolFeedDto[], health };
  }, [watched]);
  const polled = usePolled(read, POLL_MS);
  return { feeds: polled.data?.feeds ?? null, health: polled.data?.health ?? null, error: polled.error, reload: polled.refresh };
}

export type Feeds = ReturnType<typeof useFeeds>;
