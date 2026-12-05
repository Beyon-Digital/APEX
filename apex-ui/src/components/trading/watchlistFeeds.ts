import { createContext } from 'react';
import type { SymbolFeedDto } from '../../lib/types';

/**
 * The feeds reach their cells this way, not through the column definitions: a new definition would
 * draw every cell afresh at each read, closing a menu that is open in one.
 */
export const WatchlistFeeds = createContext<{ feeds: Record<string, SymbolFeedDto>; refresh: () => void }>({ feeds: {}, refresh: () => {} });
