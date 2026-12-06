// What the Connections screen says about each adapter, from what the app reports and nothing else.
import type {
  AdapterCapabilities, AdapterConfigDto, AdapterHealthDto, AdapterSchemaDto, AssetClass, BrokerConnectionDto, SymbolFeedDto, VaultStatus,
} from '../../lib/types';
import type { Tone } from '../app/StatusLabel';

export interface ConnectionState {
  tone: Tone;
  word: string;
  /** Why, or what to do about it. */
  detail?: string;
}

export const emptyConfig = (id: string): AdapterConfigDto => ({ adapter_id: id, enabled: true, settings: {}, secrets_configured: [] });

export const hasSaved = (config: AdapterConfigDto) => config.secrets_configured.length > 0 || Object.keys(config.settings).length > 0;

const ASSETS: Record<AssetClass, string> = {
  equity: 'equities', etf: 'ETFs', fund: 'funds', index: 'indices', future: 'futures', option: 'options',
  currency: 'currencies', commodity: 'commodities', crypto: 'crypto', prediction: 'prediction markets',
};

export function coversText(classes: AssetClass[]): string {
  const words = classes.map((c) => ASSETS[c] ?? c).join(', ');
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** The health the app reports for an adapter, which names a feed by either of its ids. */
function healthOf(adapter: AdapterCapabilities, role: 'market_data' | 'execution', health: AdapterHealthDto[]) {
  return health.find((h) => h.adapter_type === role && (h.adapter_id === adapter.id || h.adapter_id === adapter.market_data?.feed_id));
}

function unwell(found: AdapterHealthDto | undefined): ConnectionState | null {
  if (found?.status === 'unhealthy') return { tone: 'bad', word: 'Not working', detail: found.message };
  if (found?.status === 'degraded') return { tone: 'attention', word: 'Degraded', detail: found.message };
  return null;
}

const needsVault = (vault: VaultStatus | null): ConnectionState | null => (
  vault === 'uninitialized' ? { tone: 'off', word: 'Needs the vault', detail: 'Create a vault to set it up.' }
    : vault === 'locked' ? { tone: 'off', word: 'Needs the vault', detail: 'Unlock the vault to use its saved keys.' }
      : null);

interface SourceInput {
  adapter: AdapterCapabilities;
  /** `null` when the app could not be asked which sources are connected. */
  feeds: SymbolFeedDto[] | null;
  /** `null` when health could not be read. */
  health: AdapterHealthDto[] | null;
  vault: VaultStatus | null;
  schema?: AdapterSchemaDto;
  config: AdapterConfigDto;
  connection?: BrokerConnectionDto;
}

/** A feed as `get_symbol_feeds` names it. */
export const isFeed = (adapter: AdapterCapabilities, feedId: string) => feedId === adapter.market_data?.feed_id || feedId === adapter.id;

export function sourceState({ adapter, feeds, health, vault, schema, config, connection }: SourceInput): ConnectionState {
  if (feeds === null) return { tone: 'attention', word: 'Not known' };
  const ready = feeds.some((feed) => feed.options.some((o) => o.ready && isFeed(adapter, o.adapter_id)));
  if (ready) {
    if (health === null) return { tone: 'ok', word: 'Connected', detail: 'Its health could not be read.' };
    return unwell(healthOf(adapter, 'market_data', health)) ?? { tone: 'ok', word: 'Connected' };
  }
  if (!schema) return { tone: 'off', word: 'Not connected' };
  const vaultFirst = needsVault(vault);
  if (vaultFirst) return vaultFirst;
  if (!config.enabled) return { tone: 'off', word: 'Turned off' };
  if (connection?.status === 'auth_required') {
    return { tone: 'attention', word: 'Not connected', detail: adapter.id === 'zerodha' ? 'Needs today’s login.' : 'Needs a session token.' };
  }
  const toggle = schema.fields.find((f) => f.key === 'market_data_feed');
  if (toggle && config.settings.market_data_feed !== 'true') return { tone: 'off', word: 'Not connected', detail: `Turn on “${toggle.label}” and save.` };
  if (!hasSaved(config) && !connection?.configured) return { tone: 'off', word: 'Not set up' };
  return { tone: 'off', word: 'Not connected' };
}

interface OrderInput {
  adapter: AdapterCapabilities;
  health: AdapterHealthDto[] | null;
  vault: VaultStatus | null;
  config: AdapterConfigDto;
  connection?: BrokerConnectionDto;
}

/** Whether a live broker is ready to take orders. */
export function brokerState({ adapter, health, vault, config, connection }: OrderInput): ConnectionState {
  const vaultFirst = needsVault(vault);
  if (vaultFirst) return vaultFirst;
  if (!config.enabled) return { tone: 'off', word: 'Turned off', detail: 'Turn it on to use it.' };
  if (!connection?.execution_available) return { tone: 'off', word: 'Not set up', detail: 'Save the API key and secret.' };
  if (!connection.authenticated) return { tone: 'attention', word: 'Needs today’s login', detail: 'No order can be sent until you log in.' };
  return unwell(healthOf(adapter, 'execution', health ?? [])) ?? { tone: 'ok', word: 'Logged in' };
}

export interface Coverage {
  /** Watched symbols this source is supplying now. */
  serving: number;
  /** Watched symbols it can supply; `null` when the app did not say. */
  supports: number | null;
}

export function coverage(adapter: AdapterCapabilities, feeds: SymbolFeedDto[], watched: string[]): Coverage {
  const rows = feeds.filter((feed) => watched.includes(feed.symbol));
  const listed = rows.some((feed) => feed.options.some((o) => isFeed(adapter, o.adapter_id)));
  return {
    serving: rows.filter((feed) => feed.active !== null && isFeed(adapter, feed.active)).length,
    supports: listed ? rows.filter((feed) => feed.options.some((o) => o.supports && isFeed(adapter, o.adapter_id))).length : null,
  };
}

export function coverageText({ serving, supports }: Coverage, watched: number): string | null {
  if (watched === 0) return null;
  if (serving > 0) return `Serves ${serving} of ${watched} watchlist symbols`;
  return supports === null ? null : `Can serve ${supports} of ${watched} watchlist symbols`;
}

/** The name a source goes by in the symbol list. */
export function feedName(feeds: SymbolFeedDto[], feedId: string): string {
  for (const feed of feeds) {
    const option = feed.options.find((o) => o.adapter_id === feedId);
    if (option) return option.name;
  }
  return feedId;
}

/** Where live data comes from, in one line. */
export function dataAnswer(feeds: SymbolFeedDto[] | null, failed: boolean, watched: string[]): string {
  if (feeds === null) return failed ? 'Not known' : 'Reading sources…';
  if (watched.length === 0) return 'No symbols on your watchlists';
  const serving = new Map<string, number>();
  for (const feed of feeds) {
    if (feed.active && watched.includes(feed.symbol)) serving.set(feed.active, (serving.get(feed.active) ?? 0) + 1);
  }
  const total = [...serving.values()].reduce((sum, n) => sum + n, 0);
  const of = `${total} of ${watched.length} symbols`;
  if (serving.size === 0) return `No source yet for ${watched.length} symbols`;
  if (serving.size > 2) return `${serving.size} sources, ${of}`;
  const [first] = serving.keys();
  if (serving.size === 1) {
    const quality = feeds.flatMap((f) => f.options).find((o) => o.adapter_id === first)?.quality;
    // A plugin's name already says what it is.
    return `${feedName(feeds, first)}${quality && quality !== 'plugin' ? ` (${quality})` : ''}, ${of}`;
  }
  return `${[...serving.keys()].map((id) => feedName(feeds, id)).join(' and ')}, ${of}`;
}
