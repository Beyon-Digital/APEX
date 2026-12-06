import type { QuoteDto, OrderDto, PositionDto, NewOrderRequestDto, RiskStatusDto, MLModelDto, MLTrainingRequestDto, MLTrainingResultDto, SystemHealthDto, AdapterHealthDto, AlertRuleDto, StrategyFileDto, StrategyRecordDto, StrategyExecutionResultDto, StrategyBacktestRequestDto, StrategyBacktestResultDto, AccountBalanceDto, BrokerConnectionDto, AppSettingsDto, AppSettingsUpdateDto, NotebookCellExecutionDto, NotebookDocumentDto, NotebookRunRequestDto, NotebookSummaryDto, OHLCVDto, NewsItemDto, NewsFeedDto, OrderBookDto, GraphDto, ScanOutputDto, ScanRequestDto, CopilotMessageDto, CopilotReplyDto, IndicatorResultDto, QuantStatsDto, RegressionDto, ModelSignalDto, AutomationDto, CreateAutomationDto, AutomationPreviewDto, StrategySessionInfoDto, ChatGptStatusDto, ChatGptModelDto, SymbolFeedDto, VaultStatusDto, AdapterSchemaDto, AdapterConfigDto, SaveAdapterConfigRequest, AdapterTestResultDto, EnvImportResultDto, LiveStatusDto, OrderPreviewDto, ClosePositionRequestDto, ClosePreviewDto, KillSwitchResultDto, SymbolSearchResultDto, AdapterCapabilities, ActivityDto, BuildDatasetRequestDto, DatasetInfoDto, DatasetPreviewDto, FeatureDefDto, ModelDetailDto, ModelSignalHistoryDto, ExpressionCheckDto, SymbolDataDto, AlgorithmDto, EstimatorFileDto, RecipeDto, RecipeCheckDto, BuildingBlocksDto, VersionedKind, VersionDto, VersionContentDto, VersionedObjectDto, LedgerVerifyDto, LedgerStatusDto, OrderEventDto, OrderSourceDto, AlertDto, PluginListDto, PluginPreviewDto, PluginInstallRequestDto, PluginViewDto } from './types';
import { mockApproveTools, mockPythonReply, mockPythonRuns } from './mockCopilot';
import { handleMlMock, mockEstimatorSource, recordMockActivity } from './mockMl';
import { handleRunMock, setMockSessions } from './mockRun';
import { handlePluginMock, mockPluginCapabilities, mockPluginFeedOptions, mockPluginPricing, patchMockPlugin } from './mockPlugins';
import { handleStrategyMock, mockStrategySource, setMockBacktest, writeStrategyAsCopilot, type MockBacktestPatch } from './mockStrategy';
import { isSecretKey, ledgerHead, ledgerOrderEvent, ledgerPut, ledgerTombstone, redactConfig, redactUserinfo, REDACTED, registerLedgerApplier } from './mockLedger';

const IS_TAURI = typeof window !== 'undefined' && '__TAURI__' in window;

/** Turn ids the web mock has already paused for approval (see copilot_chat). */
const mockApprovalPaused = new Set<string>();

const mockPositions: PositionDto[] = [];
const mockOrders: OrderDto[] = [];
let mockAlertRules: AlertRuleDto[] = [];
let mockNotebooks: NotebookDocumentDto[] = [
  {
    title: 'Market Research',
    path: 'notebooks/market-research.apexnb.json',
    updated_at: new Date().toISOString(),
    cells: [
      {
        id: 'nb-cell-1',
        kind: 'markdown',
        content: '# Market Research\n\nUse this notebook for quick experiments and notes.',
        output: null,
      },
      {
        id: 'nb-cell-2',
        kind: 'code',
        content: 'prices = [101.5, 102.2, 104.1]\nprint("Average", sum(prices) / len(prices))',
        output: 'Average 102.6',
      },
    ],
  },
];
let mockAutomations: AutomationDto[] = [];

// Immutable audit ledger (mock): what is saved is recorded as versions. Volatile fields are left out so
// saving an unchanged object is a no-op, as in the real ledger.
const automationText = (a: AutomationDto): string =>
  JSON.stringify(Object.fromEntries(Object.entries(a).filter(([k]) => !['last_run_at', 'last_result', 'orders_today'].includes(k))), null, 2);
const notebookText = (n: NotebookDocumentDto): string => JSON.stringify({ title: n.title, path: n.path, cells: n.cells }, null, 2);
// Files that already exist when the app starts are registered as version 1 (the real app does this on startup).
if (import.meta.env.DEV) {
  for (const n of mockNotebooks) ledgerPut('notebook', n.path, notebookText(n), 'system', 'Existing file registered');
}
// Switching live rules on, as the desktop app's engine rules it.
const mockIsLiveRule = (a: AutomationDto) => a.broker_id !== 'paper';
/** Everything a rule would do: what a confirmation to switch it on is bound to. */
const mockDefinition = (a: AutomationDto) =>
  JSON.stringify([a.id, a.name, a.kind, a.symbol, a.model_id, a.interval_secs, a.quantity, a.threshold, a.broker_id, a.allow_short, a.created_at]);
const mockSwitchFingerprint = (a: AutomationDto) => `switch-automation-on|${mockDefinition(a)}`;
if (import.meta.env.DEV) registerLedgerApplier('automation', (id, text) => {
  const parsed = JSON.parse(text) as AutomationDto;
  const existing = mockAutomations.find((a) => a.id === id);
  // A restore never switches a live rule on: it stays on only if it is on now and would do the same.
  const enabled = parsed.enabled && (!mockIsLiveRule(parsed) || Boolean(existing?.enabled && mockDefinition(existing) === mockDefinition(parsed)));
  const next: AutomationDto = { ...parsed, enabled, last_run_at: existing?.last_run_at ?? null, last_result: existing?.last_result ?? null, orders_today: existing?.orders_today ?? 0 };
  mockAutomations = existing ? mockAutomations.map((a) => (a.id === id ? next : a)) : [...mockAutomations, next];
  if (enabled !== parsed.enabled) ledgerPut('automation', id, automationText(next), 'user', `Switched off automation ${next.name}: a restore never switches a live automation on`);
});
if (import.meta.env.DEV) registerLedgerApplier('notebook', (path, text) => {
  const parsed = JSON.parse(text) as NotebookDocumentDto;
  const next: NotebookDocumentDto = { ...parsed, updated_at: new Date().toISOString() };
  mockNotebooks = mockNotebooks.some((n) => n.path === path) ? mockNotebooks.map((n) => (n.path === path ? next : n)) : [...mockNotebooks, next];
});

/** Who produced a mock order. Real orders carry this from the caller; the mock reads it from the order tag ("automation:<id>", "strategy:<path>", "copilot:<turn>"). */
function mockOrderSource(tag: string | null | undefined): OrderSourceDto {
  const [kind, ...rest] = (tag ?? '').split(':');
  const id = rest.join(':');
  if (kind === 'automation' || kind === 'strategy') {
    const head = ledgerHead(kind, id);
    return { kind, id, version: head?.version ?? null, hash: head?.content_hash ?? null };
  }
  if (kind === 'copilot') return { kind, id, version: null, hash: null };
  return { kind: 'manual', id: '', version: null, hash: null };
}
const SOURCE_ACTOR: Record<string, string> = { manual: 'user', copilot: 'copilot', automation: 'automation', strategy: 'strategy', kill_switch: 'user' };
const mockFeedPrefs = new Map<string, string>();
let mockChatGpt: ChatGptStatusDto = { state: 'signed_out', email: null, plan_usage: false, message: null, use_for_copilot: false, model: null };
// Browser mock: vault starts unlocked so web-mode specs are not gated. A first-run spec asks for
// another start with `window.__mockVaultStart`.
let mockVaultStatus: VaultStatusDto['status'] = (import.meta.env.DEV && (globalThis as { __mockVaultStart?: VaultStatusDto['status'] }).__mockVaultStart) || 'unlocked';
const mockAdapterConfigs = new Map<string, AdapterConfigDto>();
const mockLive: LiveStatusDto = { armed: false, orders_today: 0, max_orders_per_day: 50, max_qty_per_order: 1000, halted: false };
const mockConfirmations = new Map<string, { order: string; expiresAt: number }>();
let mockConfirmationTtlSecs = 60;
/** Order update events, which the desktop app sends as `order-update`. */
const mockOrderListeners = new Set<(order: OrderDto) => void>();
const emitMockOrder = (order: OrderDto) => mockOrderListeners.forEach((listener) => listener({ ...order }));
const mockAlertListeners = new Set<(alert: AlertDto) => void>();
/** What a spec has changed about the mock order book. */
let mockBookPatch: Partial<OrderBookDto> | null = null;
const isWorking = (status: string) => ['Pending', 'Open', 'PartiallyFilled'].includes(status);
const MOCK_ORDER_TYPE: Record<string, string> = { market: 'Market', limit: 'Limit', stop: 'Stop', stop_limit: 'StopLimit', stoplimit: 'StopLimit' };
/** The margin product of mock orders that carry one, as a broker with products lists them. */
const mockOrderProducts = new Map<string, string>();
const MOCK_CLOSABLE_PRODUCTS = ['CNC', 'MIS', 'NRML', 'MTF'];
/** The exchange an APEX symbol names at Zerodha. */
const mockExchange = (symbol: string) => (symbol.endsWith('.BO') ? 'BSE' : symbol.includes(':') ? symbol.split(':')[0] : 'NSE');
/** The row an order falls into: Zerodha keeps one for each product, delivery or carry by default. */
function mockRowOf(r: NewOrderRequestDto): { product: string | null; exchange: string | null } {
  if (r.broker_id !== 'zerodha') return { product: null, exchange: null };
  const exchange = mockExchange(r.symbol);
  return { exchange, product: r.product?.toUpperCase() ?? (exchange === 'NSE' || exchange === 'BSE' ? 'CNC' : 'NRML') };
}
const mockCloseFingerprint = (r: ClosePositionRequestDto) => ['close-position', r.broker_id, r.symbol, r.exchange, r.product, r.side.toLowerCase(), r.quantity].join('|');
/** The order a close goes out as. */
const mockCloseOrder = (r: ClosePositionRequestDto): NewOrderRequestDto => ({
  broker_id: r.broker_id, symbol: r.symbol, side: r.side.toLowerCase() === 'sell' ? 'buy' : 'sell', order_type: 'market',
  quantity: r.quantity, price: null, stop_price: null, tag: 'close', product: r.product,
});
/** What stands in the way of sending a live order, as a preview lists it. */
function mockWarnings(brokerId: string, quantity: number): string[] {
  const warnings: string[] = [];
  if (brokerId === 'paper') return warnings;
  if (!mockLive.armed) warnings.push('Live trading is not armed.');
  if (quantity > mockLive.max_qty_per_order) warnings.push(`Quantity exceeds the live per-order limit of ${mockLive.max_qty_per_order}.`);
  if (mockLive.orders_today >= mockLive.max_orders_per_day) warnings.push('Daily live order limit reached.');
  if (mockLive.halted) warnings.push('Trading is halted by the risk engine.');
  return warnings;
}
/** The desktop app's reduce-only check, against the mock broker's books. Throws what it would refuse. */
function mockCheckClose(r: ClosePositionRequestDto): { held: number; working: number } {
  if (!(Number.isFinite(r.quantity) && r.quantity > 0)) throw new Error('Enter a quantity above zero; nothing was sent');
  const label = r.product ? `${r.symbol} ${r.product}` : r.symbol;
  const row = mockPositions.find((p) => p.broker_id === r.broker_id && p.symbol === r.symbol && p.quantity !== 0
    && (p.product ?? null) === r.product && (p.exchange ?? null) === r.exchange);
  if (!row) throw new Error(`The ${label} position is no longer open at ${r.broker_id}; nothing was sent`);
  const direction = (side: string) => (side.toLowerCase() === 'sell' ? 'short' : 'long');
  if (direction(row.side) !== direction(r.side)) throw new Error(`The ${label} position is now ${direction(row.side)}, not ${direction(r.side)}; nothing was sent`);
  if (r.broker_id === 'zerodha') {
    if (!r.product) throw new Error(`Zerodha did not name the product of ${r.symbol}; close it in Kite`);
    if (!MOCK_CLOSABLE_PRODUCTS.includes(r.product)) throw new Error(`${r.symbol} is held as ${r.product}, which a plain order cannot close; exit it in Kite`);
    if (r.exchange !== mockExchange(r.symbol)) throw new Error(`APEX cannot tell which exchange ${r.symbol} trades on; close it in Kite`);
  }
  const closing = mockCloseOrder(r).side;
  const claims = mockOrders.filter((o) => {
    const sentAs = mockOrderProducts.get(o.id);
    return o.broker_id === r.broker_id && o.symbol === r.symbol && o.side.toLowerCase() === closing && isWorking(o.status)
      && (!sentAs || !r.product || sentAs === r.product);
  });
  const held = Math.abs(row.quantity);
  const working = claims.reduce((total, o) => total + Math.max(o.quantity - o.filled_qty, 0), 0);
  const closable = Math.max(held - working, 0);
  if (r.quantity > closable) {
    if (working <= 0) throw new Error(`The ${label} position is ${held}, so ${r.quantity} cannot be closed; nothing was sent`);
    const doubt = claims.some((o) => o.id.startsWith('unknown-')) ? ` One of them has an unknown outcome: check ${r.broker_id}.` : '';
    throw new Error(`Only ${closable} of the ${held} in ${label} can be closed: working orders already cover ${working}. Cancel them or close less; nothing was sent.${doubt}`);
  }
  return { held, working };
}
/** Identifies exactly what was previewed, as the desktop app's live guard does. */
const mockFingerprint = (r: NewOrderRequestDto) => [r.broker_id, r.symbol, r.side.toLowerCase(), r.order_type.toLowerCase(), r.quantity, r.price, r.stop_price, r.product?.toUpperCase() ?? ''].join('|');
interface MockFault { error?: string; delayMs?: number; times?: number }
const MOCK_MASTER: SymbolSearchResultDto[] = [
  { symbol: 'RELIANCE.NS', name: 'Reliance Industries', exchange: 'NSE', source: 'local' },
  { symbol: 'TCS.NS', name: 'Tata Consultancy Services', exchange: 'NSE', source: 'local' },
  { symbol: 'INFY.NS', name: 'Infosys', exchange: 'NSE', source: 'local' },
  { symbol: 'HDFCBANK.NS', name: 'HDFC Bank', exchange: 'NSE', source: 'local' },
  { symbol: 'SBIN.NS', name: 'State Bank of India', exchange: 'NSE', source: 'local' },
  { symbol: 'AAPL', name: 'Apple Inc.', exchange: 'NASDAQ', source: 'local' },
  { symbol: 'MSFT', name: 'Microsoft Corporation', exchange: 'NASDAQ', source: 'local' },
  { symbol: 'GOOGL', name: 'Alphabet Inc.', exchange: 'NASDAQ', source: 'local' },
  { symbol: 'TSLA', name: 'Tesla, Inc.', exchange: 'NASDAQ', source: 'local' },
  { symbol: 'BTC-USD', name: 'Bitcoin USD', exchange: 'CCC', source: 'local' },
];
const MOCK_ADAPTER_SCHEMAS: AdapterSchemaDto[] = [
  { adapter_id: 'zerodha', display_name: 'Zerodha Kite', category: 'broker', description: 'Indian equities and derivatives. Create a Kite Connect app, then log in daily to get an access token.', fields: [
    { key: 'api_key', label: 'API key', kind: 'secret', required: true, help: 'From the Kite Connect developer console.' },
    { key: 'api_secret', label: 'API secret', kind: 'secret', required: true, help: 'Used once per login to exchange the request token.' },
    { key: 'redirect_url', label: 'Redirect URL', kind: 'text', required: false, help: 'Must match the redirect URL registered on your Kite Connect app.' },
  ] },
  { adapter_id: 'angel_one', display_name: 'Angel One', category: 'broker', description: 'SmartAPI access to Indian markets.', fields: [
    { key: 'api_key', label: 'API key', kind: 'secret', required: true, help: '' },
    { key: 'client_code', label: 'Client code', kind: 'text', required: true, help: 'Your Angel One login id.' },
  ] },
  { adapter_id: 'groww', display_name: 'Groww', category: 'broker', description: 'Groww trading API.', fields: [
    { key: 'api_key', label: 'API key', kind: 'secret', required: true, help: '' },
  ] },
  { adapter_id: 'robinhood', display_name: 'Robinhood', category: 'broker', description: 'US equities and crypto.', fields: [
    { key: 'client_id', label: 'Client id', kind: 'secret', required: false, help: 'Required for order execution; market data only needs an access token.' },
  ] },
  { adapter_id: 'coinbase', display_name: 'Coinbase Pro', category: 'broker', description: 'Crypto trading and market data.', fields: [
    { key: 'api_key', label: 'API key', kind: 'secret', required: false, help: 'Required for order execution.' },
    { key: 'api_secret', label: 'API secret', kind: 'secret', required: false, help: '' },
    { key: 'passphrase', label: 'Passphrase', kind: 'secret', required: false, help: '' },
    { key: 'market_data_feed', label: 'Stream public market data', kind: 'toggle', required: false, help: 'Opens a live Coinbase price feed for matching watchlist symbols.' },
  ] },
  { adapter_id: 'polymarket', display_name: 'Polymarket', category: 'data', description: 'Prediction-market data (experimental).', fields: [
    { key: 'market_data_feed', label: 'Stream public market data', kind: 'toggle', required: false, help: 'Opens a live Polymarket price feed for matching watchlist symbols.' },
  ] },
  { adapter_id: 'binance', display_name: 'Binance', category: 'broker', description: 'Crypto spot trading and market data.', fields: [
    { key: 'api_key', label: 'API key', kind: 'secret', required: false, help: 'Required for order execution.' },
    { key: 'api_secret', label: 'API secret', kind: 'secret', required: false, help: '' },
    { key: 'testnet', label: 'Use testnet', kind: 'toggle', required: false, help: 'Route orders to the Binance testnet.' },
    { key: 'market_data_feed', label: 'Stream public market data', kind: 'toggle', required: false, help: 'Opens a live Binance price feed for matching watchlist symbols.' },
  ] },
  { adapter_id: 'llm:copilot', display_name: 'Copilot (OpenRouter)', category: 'llm', description: 'API key for this inference provider.', fields: [
    { key: 'api_key', label: 'API key', kind: 'secret', required: false, help: '' },
  ] },
];
// The adapter registry, as `list_adapter_capabilities` returns it (registry order).
const BASIC_ORDER_TYPES = ['market', 'limit', 'stop', 'stop_limit'];
function mockAdapter(
  id: string, display_name: string, short_name: string, asset_classes: AdapterCapabilities['asset_classes'],
  rest: Partial<AdapterCapabilities> & { blocked: string | null },
): AdapterCapabilities {
  const { blocked, ...patch } = rest;
  return {
    id, display_name, short_name, maturity: 'stable', asset_classes, configurable: true, market_data: null, execution: null,
    shorting: { supported: false, enabled: false }, live_order_entry: { allowed: blocked === null, blocked_reason: blocked }, ...patch,
  };
}
const mockFeed = (feed_id: string, feed_name: string, quality: 'delayed' | 'live' | 'exchange', depth = false) => ({ feed_id, feed_name, quality, depth });
const mockExecution = (order_types: string[], time_in_force: 'day'[], simulated = false) => ({ simulated, order_types, time_in_force, order_fields: [] });
// A function rather than a constant: calls at the top level would keep the mock in release builds.
const mockRegistry = (): AdapterCapabilities[] => [
  mockAdapter('yahoo_finance', 'Yahoo Finance', 'YF', ['equity', 'etf', 'fund', 'index', 'future', 'currency', 'crypto'], {
    configurable: false, market_data: mockFeed('yahoo', 'Yahoo Finance', 'delayed'),
    blocked: 'Live orders are disabled for Yahoo Finance: it is a data feed and takes no orders.',
  }),
  mockAdapter('paper', 'Paper Trading', 'PT', ['equity', 'etf', 'fund', 'index', 'future', 'option', 'currency', 'commodity', 'crypto'], {
    configurable: false, execution: mockExecution(BASIC_ORDER_TYPES, [], true), shorting: { supported: true, enabled: true },
    blocked: 'Paper orders are simulated and never reach a market.',
  }),
  mockAdapter('zerodha', 'Zerodha Kite', 'ZK', ['equity', 'etf', 'index', 'future', 'option'], {
    market_data: mockFeed('zerodha_kite', 'Zerodha Kite', 'live'),
    execution: {
      ...mockExecution(BASIC_ORDER_TYPES, ['day']),
      order_fields: [{ key: 'product', label: 'Product', options: [
        { value: 'CNC', label: 'CNC (delivery)' }, { value: 'MIS', label: 'MIS (intraday)' }, { value: 'NRML', label: 'NRML (F&O carry)' },
      ] }],
    },
    shorting: { supported: true, enabled: false }, blocked: null,
  }),
  mockAdapter('angel_one', 'Angel One', 'AO', ['equity'], {
    maturity: 'experimental', market_data: mockFeed('angel_one', 'Angel One', 'live'), execution: mockExecution(BASIC_ORDER_TYPES, ['day']),
    blocked: 'Live orders are disabled for Angel One: instruments are not mapped and refusals read as success.',
  }),
  mockAdapter('groww', 'Groww', 'GW', ['equity'], {
    maturity: 'experimental', market_data: mockFeed('groww', 'Groww', 'live'), execution: mockExecution(BASIC_ORDER_TYPES, ['day']),
    blocked: 'Live orders are disabled for Groww: the order endpoints are unverified.',
  }),
  mockAdapter('robinhood', 'Robinhood', 'RH', ['equity'], {
    maturity: 'experimental', market_data: mockFeed('robinhood', 'Robinhood', 'live'), execution: mockExecution(BASIC_ORDER_TYPES, ['day']),
    blocked: 'Live orders are disabled for Robinhood: the adapter cannot place orders correctly.',
  }),
  mockAdapter('binance', 'Binance', 'BN', ['crypto'], {
    maturity: 'experimental', market_data: mockFeed('binance', 'Binance', 'exchange', true), execution: mockExecution([...BASIC_ORDER_TYPES, 'trailing_stop'], []),
    blocked: 'Live orders are disabled for Binance: changing an order cancels it, and fills are not detected.',
  }),
  mockAdapter('coinbase', 'Coinbase Pro', 'CB', ['crypto'], {
    maturity: 'experimental', market_data: mockFeed('coinbase', 'Coinbase', 'exchange'), execution: mockExecution(['market', 'limit', 'stop'], []),
    blocked: 'Live orders are disabled for Coinbase: request signing and order changes are broken.',
  }),
  mockAdapter('polymarket', 'Polymarket', 'PM', ['prediction'], {
    maturity: 'experimental', market_data: mockFeed('polymarket', 'Polymarket', 'exchange'),
    blocked: 'Live orders are disabled for Polymarket: the adapter is a stub.',
  }),
];

/** The registry, with any change a spec asked for before the app started (`window.__mockCapabilityPatch`). */
function mockCapabilities(): AdapterCapabilities[] {
  const patches = (globalThis as { __mockCapabilityPatch?: Record<string, Record<string, any> | null> }).__mockCapabilityPatch ?? {};
  return mockRegistry().flatMap((entry) => {
    const patch = patches[entry.id];
    if (patch === null) return [];
    if (!patch) return [entry];
    return [{ ...entry, ...patch, execution: patch.execution ? { ...entry.execution!, ...patch.execution } : entry.execution }];
  });
}

/** Why the desktop app would refuse an order for this broker; `null` for paper and Zerodha. */
function mockBlockReason(brokerId: string): string | null {
  const adapter = mockCapabilities().find((a) => a.id === brokerId);
  if (!adapter) return 'Live orders are disabled: this adapter is not registered.';
  return adapter.execution?.simulated || adapter.live_order_entry.allowed ? null : adapter.live_order_entry.blocked_reason;
}

let mockBrokerConnections: BrokerConnectionDto[] = [
  {
    broker_id: 'paper',
    display_name: 'Paper Trading',
    mode: 'paper',
    status: 'ready',
    configured: true,
    authenticated: true,
    execution_available: true,
    market_data_available: false,
    token_field_label: '',
    message: 'Paper trading is active for safe simulated execution.',
    can_short: true,
  },
  {
    broker_id: 'zerodha',
    display_name: 'Zerodha Kite',
    mode: 'live',
    status: 'auth_required',
    configured: true,
    authenticated: false,
    execution_available: true,
    market_data_available: true,
    token_field_label: 'Access Token',
    message: 'Zerodha Kite is configured for live orders, account access, and market data. Paste an Access Token to enable live connectivity.',
    can_short: false,
  },
  {
    broker_id: 'angel_one',
    display_name: 'Angel One',
    mode: 'live',
    status: 'auth_required',
    configured: true,
    authenticated: false,
    execution_available: true,
    market_data_available: true,
    token_field_label: 'JWT Token',
    message: 'Angel One is configured for live orders, account access, and market data. Paste a JWT Token to enable live connectivity.',
    can_short: false,
    live_blocked_reason: 'Live orders are disabled for Angel One: instruments are not mapped and refusals read as success.',
  },
  {
    broker_id: 'groww',
    display_name: 'Groww',
    mode: 'live',
    status: 'auth_required',
    configured: true,
    authenticated: false,
    execution_available: true,
    market_data_available: true,
    token_field_label: 'Access Token',
    message: 'Groww is configured for live orders, account access, and market data. Paste an Access Token to enable live connectivity.',
    can_short: false,
    live_blocked_reason: 'Live orders are disabled for Groww: the order endpoints are unverified.',
  },
  {
    broker_id: 'robinhood',
    display_name: 'Robinhood',
    mode: 'live',
    status: 'auth_required',
    configured: true,
    authenticated: false,
    execution_available: true,
    market_data_available: true,
    token_field_label: 'Access Token',
    message: 'Robinhood is configured for live orders, account access, and market data. Paste an Access Token to enable live connectivity.',
    can_short: false,
    live_blocked_reason: 'Live orders are disabled for Robinhood: the adapter cannot place orders correctly.',
  },
];

let mockAppSettings: AppSettingsDto = {
  config_path: 'config/apex.toml',
  runtime_storage_backend: 'sqlite',
  runtime_storage_target: 'data/apex.db',
  general: {
    data_dir: 'data',
  },
  market_data: {
    adapter: 'yahoo_finance',
    available_adapters: ['yahoo_finance', 'zerodha', 'angel_one', 'groww', 'robinhood'],
  },
  execution: {
    adapter: 'paper',
    available_adapters: ['paper', 'zerodha', 'angel_one', 'groww', 'robinhood'],
  },
  risk: {
    max_daily_loss: 50_000,
    max_order_value: 500_000,
  },
  storage: {
    backend: 'sqlite',
    sqlite_path: 'apex.db',
    postgres_url: '',
    wal_mode: true,
    pool_size: 4,
    available_backends: ['sqlite', 'timescale'],
  },
  appearance: { theme: 'system', density: 'comfortable' },
  llm: {
    active: 'openrouter',
    providers: [
      {
        id: 'openrouter',
        name: 'OpenRouter',
        base_url: 'https://openrouter.ai/api/v1',
        model: 'openrouter/free',
        api_kind: 'chat',
        api_key_env: 'OPEN_ROUTER',
        max_tokens: 1024,
        key_configured: false,
      },
    ],
  },
  acp: { command: '', cwd: '' },
};

function cloneMockSettings(): AppSettingsDto {
  return JSON.parse(JSON.stringify(mockAppSettings)) as AppSettingsDto;
}

// Settings file (mock): the ledger keeps a REDACTED copy of config/apex.toml, as the real one does.
const SETTINGS_OBJECT_ID = 'config/apex.toml';
const tomlValue = (v: unknown): string => (typeof v === 'string' ? JSON.stringify(v) : String(v));
function settingsFileText(s: AppSettingsDto): string {
  const section = (name: string, entries: [string, unknown][]) => [`[${name}]`, ...entries.map(([k, v]) => `${k} = ${tomlValue(v)}`), ''].join('\n');
  return [
    section('general', [['data_dir', s.general.data_dir]]),
    section('market_data', [['adapter', s.market_data.adapter]]),
    section('execution', [['adapter', s.execution.adapter]]),
    section('risk', [['max_daily_loss', s.risk.max_daily_loss], ['max_order_value', s.risk.max_order_value]]),
    section('storage', [['backend', s.storage.backend], ['sqlite_path', s.storage.sqlite_path], ['postgres_url', s.storage.postgres_url], ['wal_mode', s.storage.wal_mode], ['pool_size', s.storage.pool_size]]),
    section('appearance', [['theme', s.appearance.theme], ['density', s.appearance.density]]),
    section('llm', [['active', s.llm.active]]),
    ...s.llm.providers.map((p) => section(`llm.providers.${p.id}`, [['base_url', p.base_url], ['model', p.model], ['api_kind', p.api_kind]])),
    section('acp', [['command', s.acp.command], ['cwd', s.acp.cwd]]),
  ].join('\n');
}
/** Only the redacted text ever reaches the ledger. */
const recordSettingsVersion = (s: AppSettingsDto, summary: string) =>
  ledgerPut('settings', SETTINGS_OBJECT_ID, redactConfig(settingsFileText(s)), 'user', summary);
/** Flatten the settings file to "section.key" pairs, to say what a save changed. */
function settingsPairs(s: AppSettingsDto): Map<string, string> {
  const pairs = new Map<string, string>();
  let section = '';
  for (const line of settingsFileText(s).split('\n')) {
    const head = /^\[(.+)\]$/.exec(line);
    if (head) section = head[1];
    else if (line.includes(' = ')) pairs.set(`${section}.${line.slice(0, line.indexOf(' = '))}`, line.slice(line.indexOf(' = ') + 3));
  }
  return pairs;
}
/** "risk.max_daily_loss: 50000 -> 60000". Secret values are never written: they are redacted or, for URLs, only their password. */
function describeSettingsChange(before: AppSettingsDto, after: AppSettingsDto): string[] {
  const a = settingsPairs(before);
  const changes: string[] = [];
  settingsPairs(after).forEach((value, key) => {
    const old = a.get(key);
    if (old === value) return;
    const shown = (v: string | undefined) => (v === undefined ? '(unset)' : isSecretKey(key) ? REDACTED : redactUserinfo(v));
    changes.push(`${key}: ${shown(old)} -> ${shown(value)}`);
  });
  return changes;
}
// The settings file that exists when the app starts is version 1 (the real app registers it on startup).
if (import.meta.env.DEV) recordSettingsVersion(mockAppSettings, 'Existing file registered');

// Alerts: the ledger keeps the rule JSON, one object per rule id.
const alertRuleText = (rule: string): string => {
  try { return JSON.stringify(JSON.parse(rule), null, 2); } catch { return rule; }
};
const describeAlert = (rule: string): string => {
  try {
    const parsed = JSON.parse(rule) as Record<string, { symbol?: string; threshold?: number }>;
    const [kind] = Object.keys(parsed);
    const body = parsed[kind] ?? {};
    return `${body.symbol ?? ''} ${kind.replace(/([a-z])([A-Z])/g, '$1 $2').toLowerCase()}${body.threshold !== undefined ? ` ${body.threshold}` : ''}`.trim();
  } catch { return 'rule'; }
};
if (import.meta.env.DEV) registerLedgerApplier('alert', (id, text) => {
  const next: AlertRuleDto = { id, rule: JSON.stringify(JSON.parse(text)), enabled: true };
  mockAlertRules = mockAlertRules.some((r) => r.id === id) ? mockAlertRules.map((r) => (r.id === id ? next : r)) : [...mockAlertRules, next];
});

/** Control-plane activity (web mock): who changed a limit, a credential, the vault or a broker. Never contains secret values. */
const recordControl = (action: string, targetId: string, summary: string, ok = true, details: string | null = null) =>
  recordMockActivity('user', action, 'system', targetId, summary, ok, details);
let failNextVaultUnlock = false;

function buildMockHealthAdapters(): AdapterHealthDto[] {
  const now = new Date().toISOString();
  const adapters: AdapterHealthDto[] = [
    { adapter_id: 'yahoo_finance', adapter_type: 'market_data', status: 'healthy', message: 'Connected', last_check: now },
    { adapter_id: 'paper', adapter_type: 'execution', status: 'healthy', message: 'Active', last_check: now },
  ];

  for (const broker of mockBrokerConnections) {
    if (broker.mode !== 'live' || !broker.configured) {
      continue;
    }

    const status = broker.authenticated ? 'healthy' : 'degraded';
    const message = broker.authenticated ? 'Connected' : 'Awaiting session token';

    if (broker.market_data_available) {
      adapters.push({
        adapter_id: broker.broker_id === 'zerodha' ? 'zerodha_kite' : broker.broker_id,
        adapter_type: 'market_data',
        status,
        message,
        last_check: now,
      });
    }

    if (broker.execution_available) {
      adapters.push({
        adapter_id: broker.broker_id,
        adapter_type: 'execution',
        status,
        message,
        last_check: now,
      });
    }
  }

  return adapters;
}

function buildMockHistoricalData(symbol: string, timeframe = '1d', limit = 100): OHLCVDto[] {
  const now = Date.now();
  const stepMs = timeframe.endsWith('m')
    ? 60_000 * Math.max(1, Number.parseInt(timeframe, 10) || 1)
    : timeframe.endsWith('h')
      ? 60 * 60_000 * Math.max(1, Number.parseInt(timeframe, 10) || 1)
      : 24 * 60 * 60_000;

  return Array.from({ length: Math.min(limit, 250) }, (_, index) => {
    const base = 150 + Math.sin(index / 4) * 4 + index * 0.15;
    const open = Number((base + Math.cos(index) * 0.8).toFixed(2));
    const close = Number((base + Math.sin(index / 2) * 1.1).toFixed(2));
    const high = Number((Math.max(open, close) + 1.25).toFixed(2));
    const low = Number((Math.min(open, close) - 1.15).toFixed(2));
    return {
      time: new Date(now - (Math.min(limit, 250) - index) * stepMs).toISOString(),
      open,
      high,
      low,
      close,
      volume: 1000 + index * 17 + symbol.length * 23,
    };
  });
}

function cloneNotebook(doc: NotebookDocumentDto): NotebookDocumentDto {
  return JSON.parse(JSON.stringify(doc)) as NotebookDocumentDto;
}

/** Send an order through the mock's guards, record it and net it. `close` is set for a close, which has a confirmation and a check of its own. */
function mockSend(req: NewOrderRequestDto, confirmationId: string | undefined, close: ClosePositionRequestDto | null): string {
  // Audit trail: every state of the order is a new, hash-chained event.
  const orderId = Math.random().toString();
  const source = mockOrderSource(req.tag);
  const actor = SOURCE_ACTOR[source.kind] ?? 'user';
  // Same shapes as the Rust order stream: `submitted`, `risk_accepted` and `risk_rejected` come before the
  // broker has an order id (empty order_id, tied to the order by data.request_id); fills carry delta_qty and
  // avg_price; the live-guard refusals are recorded as a `submitted` and a `risk_rejected` too.
  const requestId = Math.random().toString(36).slice(2);
  const isMarket = req.order_type.toLowerCase() === 'market';
  const early = (event: string, data: Record<string, unknown> = {}) => ledgerOrderEvent('', req.broker_id, event, actor, source, { request_id: requestId, ...data });
  const audit = (event: string, data: Record<string, unknown> = {}) => ledgerOrderEvent(orderId, req.broker_id, event, actor, source, data);
  const snapshot = (status: string, filled: number, avg: number) => ({
    status, filled_qty: filled, avg_price: avg, symbol: req.symbol, side: req.side.toLowerCase(), order_type: req.order_type.toLowerCase(),
    quantity: req.quantity, price: req.price ?? null, stop_price: req.stop_price ?? null, tag: req.tag ?? null,
  });
  early('submitted', { request: { ...req }, live: req.broker_id !== 'paper', confirmed: confirmationId ? true : null });
  const reject = (message: string, stage = 'live_guard'): never => { early('risk_rejected', { reason: message, stage }); throw new Error(message); };
  const live = req.broker_id !== 'paper';
  const blocked = live ? mockBlockReason(req.broker_id) : null;
  if (blocked) reject(blocked, 'experimental_adapter');
  if (live) {
    if (!mockLive.armed) reject('Live trading is not armed. Arm it in the Live panel before sending live orders.');
    if (req.quantity > mockLive.max_qty_per_order) reject(`Quantity ${req.quantity} exceeds the live per-order limit of ${mockLive.max_qty_per_order}`);
    // Single use: a confirmation is spent whether or not it matches.
    const issued = confirmationId ? mockConfirmations.get(confirmationId) : undefined;
    if (confirmationId) mockConfirmations.delete(confirmationId);
    const wanted = close ? mockCloseFingerprint(close) : mockFingerprint(req);
    if (!issued || issued.order !== wanted || issued.expiresAt < Date.now()) reject('Order was not confirmed. Review and confirm it first.');
  }
  if (close) {
    try { mockCheckClose(close); } catch (err) { reject((err as Error).message, 'reduce_only'); }
  }
  if (live) {
    if (mockLive.orders_today >= mockLive.max_orders_per_day) reject(`Daily live order limit reached (${mockLive.max_orders_per_day})`);
    if (close && mockLive.halted) reject('Risk check failed: Trading is halted by the risk engine.', 'risk');
    mockLive.orders_today += 1;
  }
  early('risk_accepted', { valued_price: req.price ?? 150.2 });
  audit('broker_ack', { request_id: requestId, broker_order_id: `${req.broker_id}-${orderId.slice(2, 8)}` });
  if (isMarket) {
    audit('fill', { ...snapshot('filled', req.quantity, 150.2), delta_qty: req.quantity });
  } else {
    audit('status', snapshot('open', 0, 0));
  }
  const sideName = req.side.toLowerCase() === 'sell' ? 'Sell' : 'Buy';
  const order: OrderDto = { id: orderId, symbol: req.symbol, side: sideName, order_type: MOCK_ORDER_TYPE[req.order_type.toLowerCase()] ?? req.order_type, quantity: req.quantity, price: req.price, stop_price: req.stop_price, status: isMarket ? 'Filled' : 'Open', filled_qty: isMarket ? req.quantity : 0, avg_price: isMarket ? 150.2 : 0, created_at: new Date().toISOString(), updated_at: new Date().toISOString(), broker_id: req.broker_id, source: 'mock' };
  mockOrders.push(order);
  if (req.product) mockOrderProducts.set(order.id, req.product.toUpperCase());
  emitMockOrder(order);
  if (!isMarket) return order.id;

  // Netted as the desktop app reports positions: a positive quantity and a side; flat ones disappear.
  const row = close ? { product: close.product, exchange: close.exchange } : mockRowOf(req);
  const at = mockPositions.findIndex((x) => x.symbol === req.symbol && x.broker_id === req.broker_id && (x.product ?? null) === row.product);
  const held = at >= 0 ? mockPositions[at] : null;
  const signed = (held ? (held.side.toLowerCase() === 'sell' ? -held.quantity : held.quantity) : 0)
    + (sideName === 'Buy' ? Number(req.quantity) : -Number(req.quantity));
  const next: PositionDto = { symbol: req.symbol, broker_id: req.broker_id, quantity: Math.abs(signed), side: signed < 0 ? 'Sell' : 'Buy', avg_price: held?.avg_price ?? 150.2, pnl: held?.pnl ?? Math.random() * 100, pnl_pct: held?.pnl_pct ?? Math.random(), ...row };
  if (signed === 0) { if (at >= 0) mockPositions.splice(at, 1); }
  else if (at >= 0) mockPositions[at] = next;
  else mockPositions.push(next);
  return order.id;
}

async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (IS_TAURI) {
    const { invoke: tauriInvoke } = await import('@tauri-apps/api/core');
    try {
      return await tauriInvoke<T>(cmd, args);
    } catch (error) {
      // Rust command errors arrive as strings; keep their actionable message.
      throw error instanceof Error ? error : new Error(typeof error === 'string' ? error : String(error));
    }
  }
  // Everything below is the browser mock used by development and tests; production builds drop it.
  if (!import.meta.env.DEV) throw new Error('APEX runs inside its desktop app; no backend is available here.');

  // Web-mode test hook: specs can opt in by defining `window.__ipcLog = []`.
  const ipcLog = (globalThis as { __ipcLog?: unknown }).__ipcLog;
  if (Array.isArray(ipcLog)) ipcLog.push({ cmd, args });
  // Web-mode test hook: `window.__mockFaults[cmd]` delays a command or makes it fail.
  const faults = (globalThis as { __mockFaults?: Record<string, MockFault> }).__mockFaults;
  const fault = faults?.[cmd];
  if (faults && fault) {
    if (fault.delayMs) await new Promise((resolve) => setTimeout(resolve, fault.delayMs));
    if (fault.error) {
      if (fault.times !== undefined && (fault.times -= 1) <= 0) delete faults[cmd];
      throw new Error(fault.error);
    }
  }
  if (cmd === 'list_adapter_capabilities') return [...mockCapabilities(), ...mockPluginCapabilities()] as any;
  const pluginResult = await handlePluginMock(cmd, args, {
    vault: () => mockVaultStatus,
    unpin: (feedId) => [...mockFeedPrefs].filter(([, feed]) => feed === feedId).forEach(([symbol]) => mockFeedPrefs.delete(symbol)),
    pinned: (feedId) => [...mockFeedPrefs].filter(([, feed]) => feed === feedId).map(([symbol]) => symbol),
  });
  if (pluginResult) return pluginResult.value as any;
  const mlResult = handleMlMock(cmd, args, () => mockAutomations);
  if (mlResult !== undefined) return mlResult as any;
  const runResult = handleRunMock(cmd, args, mockLive.armed && !mockLive.halted);
  if (runResult) return runResult.value as any;
  const strategyResult = handleStrategyMock(cmd, args);
  if (strategyResult) return strategyResult.value as any;
  // Copies, as the desktop app sends them: what a caller holds must not change under it.
  if (cmd === 'list_automations') return mockAutomations.map((a) => ({ ...a })) as any;
  if (cmd === 'create_automation') {
    const req = args?.request as CreateAutomationDto;
    const created: AutomationDto = {
      id: `auto_${mockAutomations.length + 1}`, name: req.name, kind: req.kind, symbol: req.symbol,
      model_id: req.model_id, interval_secs: req.interval_secs ?? 300, quantity: req.quantity ?? 1, threshold: req.threshold ?? 0.5,
      broker_id: req.broker_id ?? 'paper', enabled: false, created_at: new Date().toISOString(), last_run_at: null, last_result: null, orders_today: 0,
      allow_short: Boolean(req.allow_short),
    };
    created.enabled = !mockIsLiveRule(created);
    mockAutomations.push(created);
    const summary = `Created automation ${created.name}${created.enabled ? '' : ', switched off'}`;
    ledgerPut('automation', created.id, automationText(created), 'user', summary);
    recordMockActivity('user', 'automation.create', 'automation', created.id, summary);
    return { ...created } as any;
  }
  if (cmd === 'set_automation_short') {
    const rule = mockAutomations.find((a) => a.id === args?.id);
    if (!rule) throw new Error(`Unknown automation ${String(args?.id)}`);
    const allow = Boolean(args?.allow);
    if (allow) {
      const broker = mockBrokerConnections.find((b) => b.broker_id === rule.broker_id);
      if (!broker?.can_short) throw new Error(`${rule.broker_id} cannot hold short positions`);
    }
    // Widening what a live rule may do switches it off; narrowing leaves it on to cover.
    const switchedOff = allow && !rule.allow_short && rule.enabled && mockIsLiveRule(rule);
    rule.allow_short = allow;
    if (switchedOff) rule.enabled = false;
    const summary = `${allow ? 'Allowed' : 'Disallowed'} shorting for ${rule.name}${switchedOff ? ', which switched it off' : ''}`;
    ledgerPut('automation', rule.id, automationText(rule), 'user', summary);
    recordMockActivity('user', 'automation.toggle', 'automation', rule.id, summary);
    return { ...rule } as any;
  }
  if (cmd === 'preview_enable_automation') {
    const rule = mockAutomations.find((a) => a.id === args?.id);
    if (!rule) throw new Error(`Unknown automation ${String(args?.id)}`);
    const live = mockIsLiveRule(rule);
    let confirmation: string | null = null;
    if (live) {
      const blocked = mockBlockReason(rule.broker_id);
      if (blocked) throw new Error(blocked);
      confirmation = Math.random().toString(36).slice(2);
      mockConfirmations.set(confirmation, { order: mockSwitchFingerprint(rule), expiresAt: Date.now() + mockConfirmationTtlSecs * 1000 });
    }
    return { rule: { ...rule }, live, confirmation_id: confirmation, expires_in_secs: confirmation ? mockConfirmationTtlSecs : 0 } as any;
  }
  if (cmd === 'set_automation_enabled') {
    const rule = mockAutomations.find((a) => a.id === args?.id);
    if (!rule) return false as any;
    const enabled = Boolean(args?.enabled);
    const goingLive = enabled && !rule.enabled && mockIsLiveRule(rule);
    const refuse = (message: string): never => {
      recordMockActivity('user', 'automation.toggle', 'automation', rule.id, `Could not enable automation ${rule.name}`, false, message);
      throw new Error(message);
    };
    if (goingLive) {
      const blocked = mockBlockReason(rule.broker_id);
      if (blocked) refuse(blocked);
      // Single use: a confirmation is spent whether or not it matches.
      const id = args?.confirmationId as string | undefined;
      const issued = id ? mockConfirmations.get(id) : undefined;
      if (id) mockConfirmations.delete(id);
      if (!issued) refuse('Switching this live automation on was not confirmed. Review and confirm it first.');
      else if (issued.expiresAt <= Date.now()) refuse('The confirmation expired. Review and confirm again.');
      else if (issued.order !== mockSwitchFingerprint(rule)) refuse('The automation changed after it was confirmed. Review and confirm again.');
      ledgerOrderEvent('', '', 'automation_live_enabled', 'user', null, { rule_id: rule.id, name: rule.name, broker_id: rule.broker_id, definition: mockDefinition(rule) });
    }
    rule.enabled = enabled;
    const summary = `${enabled ? 'Enabled' : 'Paused'} automation ${rule.name}${goingLive ? ' (live, confirmed)' : ''}`;
    ledgerPut('automation', rule.id, automationText(rule), 'user', summary);
    recordMockActivity('user', 'automation.toggle', 'automation', rule.id, summary);
    return true as any;
  }
  if (cmd === 'delete_automation') {
    const before = mockAutomations.length;
    mockAutomations = mockAutomations.filter((a) => a.id !== args?.id);
    if (mockAutomations.length < before) ledgerTombstone('automation', String(args?.id), 'user', `Deleted automation ${String(args?.id)}`);
    if (mockAutomations.length < before) recordMockActivity('user', 'automation.delete', 'automation', String(args?.id), `Deleted automation ${String(args?.id)}`);
    return (mockAutomations.length < before) as any;
  }
  if (cmd === 'get_symbol_feeds') {
    const symbols = (args?.symbols as string[] | undefined) ?? [];
    // As the desktop app does, the Kite feed is ready once Zerodha has a session.
    const kite = Boolean(mockBrokerConnections.find((c) => c.broker_id === 'zerodha')?.authenticated);
    return symbols.map((symbol) => {
      const indian = symbol.endsWith('.NS') || symbol.endsWith('.BO');
      const preferred = mockFeedPrefs.get(symbol) ?? null;
      const options = [
        { adapter_id: 'yahoo', name: 'Yahoo Finance', quality: 'delayed', supports: true, ready: true, unavailable_reason: null },
        { adapter_id: 'zerodha_kite', name: 'Zerodha Kite', quality: 'live', supports: indian, ready: kite,
          unavailable_reason: !kite ? 'Not connected. Add or unlock it under Settings > Accounts.' : indian ? null : "Doesn't cover this symbol." },
        ...mockPluginFeedOptions(symbol),
      ];
      // A plugin that is disabled, stopped or does not know the symbol sends nothing: another feed serves it.
      const silent = preferred?.startsWith('plugin:') && !options.some((o) => o.adapter_id === preferred && o.supports && o.ready);
      return { symbol, active: preferred && !silent ? preferred : 'yahoo', preferred, options };
    }) as any;
  }
  if (cmd === 'set_symbol_provider') {
    const symbol = args?.symbol as string;
    const asked = args?.adapterId;
    if (typeof asked === 'string' && asked.startsWith('plugin:') && !mockPluginFeedOptions(symbol).some((o) => o.adapter_id === asked)) throw new Error(`Unknown data feed: ${asked}`);
    if (typeof args?.adapterId === 'string') mockFeedPrefs.set(symbol, args.adapterId);
    else mockFeedPrefs.delete(symbol);
    return undefined as any;
  }
  if (cmd === 'chatgpt_status') return { ...mockChatGpt } as any;
  if (cmd === 'chatgpt_sign_in') {
    mockChatGpt = { ...mockChatGpt, state: 'waiting', message: 'Waiting for you to finish signing in in the browser…' };
    setTimeout(() => { mockChatGpt = { ...mockChatGpt, state: 'connected', email: 'demo@example.com', plan_usage: true, message: null }; }, 700);
    recordControl('chatgpt.sign_in', 'chatgpt', 'Started ChatGPT sign-in');
    return 'https://auth.openai.com/api/accounts/authorize?client_id=dynamic_agent_client' as any;
  }
  if (cmd === 'chatgpt_sign_out') {
    mockChatGpt = { state: 'signed_out', email: null, plan_usage: false, message: null, use_for_copilot: false, model: null };
    recordControl('chatgpt.sign_out', 'chatgpt', 'Signed out of ChatGPT');
    return 'Signed out.' as any;
  }
  if (cmd === 'chatgpt_list_models') return [{ slug: 'gpt-demo', name: 'GPT Demo' }, { slug: 'gpt-demo-mini', name: 'GPT Demo Mini' }] as any;
  if (cmd === 'chatgpt_set_preferences') {
    if (args?.useForCopilot === true && mockChatGpt.state !== 'connected') throw new Error('Sign in with ChatGPT (and allow plan usage) first.');
    mockChatGpt = {
      ...mockChatGpt,
      ...(typeof args?.useForCopilot === 'boolean' ? { use_for_copilot: args.useForCopilot } : {}),
      ...(typeof args?.model === 'string' ? { model: args.model } : {}),
    };
    return { ...mockChatGpt } as any;
  }
  if (cmd === 'open_external_url') return undefined as any;
  if (cmd === 'vault_status') return { status: mockVaultStatus } as any;
  if (cmd === 'vault_init') {
    mockVaultStatus = 'unlocked';
    recordControl('vault.init', 'vault', 'Created the vault');
    return { status: mockVaultStatus } as any;
  }
  if (cmd === 'vault_unlock') {
    // The passphrase is never recorded, only whether it worked.
    if (failNextVaultUnlock || args?.passphrase === 'wrong-passphrase') {
      failNextVaultUnlock = false;
      recordControl('vault.unlock', 'vault', 'Failed to unlock the vault', false, 'Wrong passphrase');
      throw new Error('Wrong passphrase');
    }
    mockVaultStatus = 'unlocked';
    recordControl('vault.unlock', 'vault', 'Unlocked the vault');
    return { status: mockVaultStatus } as any;
  }
  if (cmd === 'vault_lock') {
    mockVaultStatus = 'locked';
    recordControl('vault.lock', 'vault', 'Locked the vault');
    return { status: mockVaultStatus } as any;
  }
  if (cmd === 'vault_change_passphrase') {
    recordControl('vault.change_passphrase', 'vault', 'Changed the vault passphrase');
    return { status: mockVaultStatus } as any;
  }
  if (cmd === 'import_env_credentials') return { source: '.env', imported: [] } as any;
  if (cmd === 'list_adapter_schemas') return MOCK_ADAPTER_SCHEMAS as any;
  if (cmd === 'get_adapter_configs') {
    return MOCK_ADAPTER_SCHEMAS.map((schema) => mockAdapterConfigs.get(schema.adapter_id)
      ?? { adapter_id: schema.adapter_id, enabled: true, settings: {}, secrets_configured: [] }) as any;
  }
  if (cmd === 'save_adapter_config') {
    const request = args?.request as SaveAdapterConfigRequest;
    const previous = mockAdapterConfigs.get(request.adapter_id);
    const secrets = new Set(previous?.secrets_configured ?? []);
    Object.entries(request.secrets).forEach(([key, value]) => { if (value.trim()) secrets.add(key); });
    request.clear_secrets.forEach((key) => secrets.delete(key));
    const saved: AdapterConfigDto = { adapter_id: request.adapter_id, enabled: request.enabled, settings: { ...(previous?.settings ?? {}), ...request.settings }, secrets_configured: [...secrets].sort() };
    mockAdapterConfigs.set(request.adapter_id, saved);
    // Field names only, never values.
    const fields = [...Object.keys(request.settings), ...Object.entries(request.secrets).filter(([, v]) => v.trim()).map(([k]) => k)];
    recordControl('adapter.save', request.adapter_id, `Saved ${request.adapter_id} settings${fields.length > 0 ? ` (${fields.join(', ')})` : ''}`);
    return saved as any;
  }
  if (cmd === 'set_adapter_enabled') {
    const id = args?.adapterId as string;
    const current = mockAdapterConfigs.get(id) ?? { adapter_id: id, enabled: true, settings: {}, secrets_configured: [] };
    const updated = { ...current, enabled: Boolean(args?.enabled) };
    mockAdapterConfigs.set(id, updated);
    recordControl('adapter.enable', id, `Adapter ${id} ${updated.enabled ? 'enabled' : 'disabled'}`, true, `enabled=${updated.enabled}`);
    return updated as any;
  }
  if (cmd === 'delete_adapter_config') {
    mockAdapterConfigs.delete(args?.adapterId as string);
    recordControl('adapter.delete', String(args?.adapterId), `Deleted the stored credentials of ${String(args?.adapterId)}`);
    return undefined as any;
  }
  if (cmd === 'test_adapter_connection') {
    const id = args?.adapterId as string;
    const configured = (mockAdapterConfigs.get(id)?.secrets_configured.length ?? 0) > 0;
    return { adapter_id: id, ok: configured, message: configured ? 'Credentials stored (web mock).' : 'No credentials stored.' } as any;
  }
  if (cmd === 'zerodha_login_url') return 'https://kite.zerodha.com/connect/login?v=3&api_key=mock' as any;
  if (cmd === 'get_live_status') return { ...mockLive } as any;
  if (cmd === 'set_live_armed') {
    mockLive.armed = Boolean(args?.armed);
    if (!mockLive.armed) mockConfirmations.clear();
    recordControl(mockLive.armed ? 'live.arm' : 'live.disarm', 'live', mockLive.armed ? 'Armed live trading' : 'Disarmed live trading');
    ledgerOrderEvent('', '', mockLive.armed ? 'live_armed' : 'live_disarmed', 'user', { kind: 'manual', id: '', version: null, hash: null });
    return { ...mockLive } as any;
  }
  if (cmd === 'kill_switch') {
    mockLive.armed = false; mockLive.halted = true;
    mockConfirmations.clear();
    ledgerOrderEvent('', '', 'kill_switch', 'user', { kind: 'kill_switch', id: '', version: null, hash: null }, { cancelled: 0, failed: 0 });
    return { cancelled: [], failed: [] } as any;
  }
  if (cmd === 'cancel_order') {
    const orderId = String(args?.orderId);
    const brokerId = String(args?.brokerId ?? '');
    const order = mockOrders.find((o) => o.id === orderId);
    if (order && !isWorking(order.status)) throw new Error(`Cannot cancel order in ${order.status} status`);
    const source: OrderSourceDto = { kind: 'manual', id: '', version: null, hash: null };
    ledgerOrderEvent(orderId, brokerId, 'cancel_requested', 'user', source);
    if (order) { order.status = 'Cancelled'; order.updated_at = new Date().toISOString(); }
    ledgerOrderEvent(orderId, brokerId, 'cancelled', 'user', source, { filled_qty: order?.filled_qty ?? 0 });
    if (order) emitMockOrder(order);
    return undefined as any;
  }
  if (cmd === 'modify_order') {
    const { orderId, brokerId, newQuantity, newPrice } = args as { orderId: string; brokerId: string; newQuantity: number | null; newPrice: number | null };
    const blocked = mockBlockReason(brokerId);
    if (blocked) throw new Error(blocked);
    if (brokerId !== 'paper') {
      if (!mockLive.armed) throw new Error('Live trading is not armed. Arm it before changing live orders.');
      if (newQuantity != null && newQuantity > mockLive.max_qty_per_order) throw new Error(`Quantity ${newQuantity} exceeds the live per-order limit of ${mockLive.max_qty_per_order}`);
      if (mockLive.halted) throw new Error('Failed to modify order: Trading is halted by the risk engine. Resolve it before modifying orders.');
    }
    const order = mockOrders.find((o) => o.id === orderId && o.broker_id === brokerId);
    if (!order) throw new Error(`Failed to modify order: Order ${orderId} not found`);
    if (!isWorking(order.status)) throw new Error(`Failed to modify order: Cannot modify order in ${order.status} status`);
    if (newQuantity != null) order.quantity = newQuantity;
    if (newPrice != null) order.price = newPrice;
    order.updated_at = new Date().toISOString();
    ledgerOrderEvent(orderId, brokerId, 'modified', 'user', { kind: 'manual', id: '', version: null, hash: null }, { requested: { quantity: newQuantity, price: newPrice } });
    emitMockOrder(order);
    return undefined as any;
  }
  if (cmd === 'preview_order') {
    const req = args?.request as NewOrderRequestDto;
    const blocked = mockBlockReason(req.broker_id);
    if (blocked) throw new Error(blocked);
    const live = req.broker_id !== 'paper';
    const warnings = mockWarnings(req.broker_id, req.quantity);
    const plugin = live ? mockPluginPricing(mockFeedPrefs.get(req.symbol)) : null;
    const ref = req.price ?? req.stop_price ?? (plugin ? null : 150.2);
    if (ref === null) warnings.push(`${req.symbol} takes its prices from ${plugin}, which never values a live order. Use a limit order, or choose another feed.`);
    let confirmation: string | null = null;
    if (live && warnings.length === 0) {
      confirmation = Math.random().toString(36).slice(2);
      mockConfirmations.set(confirmation, { order: mockFingerprint(req), expiresAt: Date.now() + mockConfirmationTtlSecs * 1000 });
    }
    return { broker_id: req.broker_id, live, estimated_value: ref === null ? null : ref * req.quantity, confirmation_id: confirmation, expires_in_secs: confirmation ? mockConfirmationTtlSecs : 0, warnings } as any;
  }
  if (cmd === 'preview_close_position') {
    const req = args?.request as ClosePositionRequestDto;
    const blocked = mockBlockReason(req.broker_id);
    if (blocked) throw new Error(blocked);
    const books = mockCheckClose(req);
    const live = req.broker_id !== 'paper';
    const warnings = mockWarnings(req.broker_id, req.quantity);
    let confirmation: string | null = null;
    if (live && warnings.length === 0) {
      confirmation = Math.random().toString(36).slice(2);
      mockConfirmations.set(confirmation, { order: mockCloseFingerprint(req), expiresAt: Date.now() + mockConfirmationTtlSecs * 1000 });
    }
    return { broker_id: req.broker_id, live, estimated_value: 150.2 * req.quantity, confirmation_id: confirmation, expires_in_secs: confirmation ? mockConfirmationTtlSecs : 0, warnings, ...books } as any;
  }
  if (cmd === 'search_symbols') {
    const q = String(args?.query ?? '').trim().toUpperCase();
    if (!q) return [] as any;
    return MOCK_MASTER.filter((r) => r.symbol.toUpperCase().includes(q) || r.name.toUpperCase().includes(q)).slice(0, 12) as any;
  }
  if (cmd === 'unsubscribe_symbols') return undefined as any;
  if (cmd === 'get_holdings') return [] as any;
  if (cmd === 'get_quote') {
    const sym = (args as any).symbol;
    return { symbol: sym, bid: 150, ask: 150.5, last: 150.2, open: 149, high: 151, low: 148, volume: 1000, change_pct: 0.5, vwap: 150, updated_at: new Date().toISOString() } as any;
  }
  if (cmd === 'place_order') {
    // A plugin's price never values a live order.
    const req = args?.request as NewOrderRequestDto;
    const plugin = req.broker_id !== 'paper' ? mockPluginPricing(mockFeedPrefs.get(req.symbol)) : null;
    if (plugin && req.order_type.toLowerCase() === 'market') throw new Error(`No live quote for ${req.symbol}; cannot verify the order against risk limits. The price shown for it may not value a live order: use a limit order`);
  }
  if (cmd === 'place_order' || cmd === 'close_position') {
    const close = cmd === 'close_position' ? (args?.request as ClosePositionRequestDto) : null;
    return mockSend(close ? mockCloseOrder(close) : (args?.request as NewOrderRequestDto), args?.confirmationId as string | undefined, close) as any;
  }
  if (cmd === 'get_positions') return [...mockPositions] as any;
  if (cmd === 'get_open_orders') return mockOrders.filter((order) => ['New', 'Pending', 'Open', 'PartiallyFilled'].includes(order.status)) as any;
  if (cmd === 'get_account_balance') {
    const brokerId = (args?.brokerId as string) || 'paper';
    const broker = mockBrokerConnections.find((connection) => connection.broker_id === brokerId);

    if (broker?.mode === 'live' && !broker.authenticated) {
      throw new Error(`${broker.display_name} is not authenticated yet`);
    }

    const balance: AccountBalanceDto = brokerId === 'robinhood'
      ? {
          total_value: 25000,
          cash: 12500,
          margin_used: 0,
          margin_available: 12500,
          unrealized_pnl: 420,
          realized_pnl: 180,
          currency: 'USD',
        }
      : {
          total_value: 1_250_000,
          cash: 845_000,
          margin_used: 120_000,
          margin_available: 725_000,
          unrealized_pnl: 12_400,
          realized_pnl: 3_250,
          currency: 'INR',
        };

    return balance as any;
  }
  if (cmd === 'reset_halt') {
    mockLive.halted = false;
    recordControl('risk.reset_halt', 'risk', 'Reset the trading halt');
    return undefined as any;
  }
  if (cmd === 'get_risk_status') return { session_pnl: mockPositions.reduce((a,b)=>a+b.pnl, 0), is_halted: mockLive.halted, max_daily_loss: 50000, halt_reason: mockLive.halted ? 'Halted by the kill switch' : null } as any;
  if (cmd === 'get_historical_data') {
    const symbol = (args?.symbol as string) || 'RELIANCE.NS';
    const timeframe = args?.timeframe as string | undefined;
    const limit = Number(args?.limit ?? 100);
    return buildMockHistoricalData(symbol, timeframe, limit) as any;
  }
  if (cmd === 'get_app_settings') {
    const settings = cloneMockSettings();
    settings.llm.providers.forEach((p) => {
      p.key_configured = mockAdapterConfigs.get(`llm:${p.id}`)?.secrets_configured.includes('api_key') ?? false;
    });
    return settings as any;
  }
  if (cmd === 'save_app_settings') {
    const request = args?.request as AppSettingsUpdateDto;
    const previousSettings = mockAppSettings;
    mockAppSettings = {
      ...mockAppSettings,
      general: { ...request.general },
      market_data: {
        adapter: request.market_data.adapter,
        available_adapters: [...mockAppSettings.market_data.available_adapters],
      },
      execution: {
        adapter: request.execution.adapter,
        available_adapters: [...mockAppSettings.execution.available_adapters],
      },
      risk: { ...request.risk },
      storage: {
        ...request.storage,
        available_backends: [...mockAppSettings.storage.available_backends],
      },
    };
    const changes = describeSettingsChange(previousSettings, mockAppSettings);
    // As the backend writes them: the version and the activity summary name the keys, the values are in the details.
    const keys = changes.map((c) => c.slice(0, c.indexOf(':')));
    recordSettingsVersion(mockAppSettings, keys.length > 0 ? `Changed ${keys.join(', ')}` : 'Settings saved (only formatting or hidden values changed)');
    recordControl('settings.save', SETTINGS_OBJECT_ID, keys.length > 0 ? `Settings saved: changed ${keys.join(', ')}` : 'Settings saved (no values changed)', true, changes.length > 0 ? changes.join('; ') : null);

    return cloneMockSettings() as any;
  }
  if (cmd === 'list_notebooks') {
    return mockNotebooks.map((notebook) => ({
      name: notebook.title,
      path: notebook.path,
      updated_at: notebook.updated_at,
    })) as any;
  }
  if (cmd === 'load_notebook') {
    const path = args?.path as string;
    const notebook = mockNotebooks.find((entry) => entry.path === path);
    if (!notebook) {
      throw new Error(`Notebook not found: ${path}`);
    }
    return cloneNotebook(notebook) as any;
  }
  if (cmd === 'create_notebook') {
    const rawPath = (args?.path as string | undefined)?.trim() || `notebooks/notebook-${mockNotebooks.length + 1}.apexnb.json`;
    const normalizedPath = rawPath.endsWith('.apexnb.json') ? rawPath : `${rawPath}.apexnb.json`;
    const created: NotebookDocumentDto = {
      title: normalizedPath.split('/').pop()?.replace(/\.apexnb\.json$/, '') || 'Research Notebook',
      path: normalizedPath,
      updated_at: new Date().toISOString(),
      cells: [
        {
          id: `nb-cell-${Date.now()}`,
          kind: 'markdown',
          content: '# Research Notebook',
          output: null,
        },
      ],
    };
    mockNotebooks = [...mockNotebooks.filter((entry) => entry.path !== normalizedPath), created];
    ledgerPut('notebook', normalizedPath, notebookText(created), 'user', `Created notebook ${created.title}`);
    return cloneNotebook(created) as any;
  }
  if (cmd === 'save_notebook') {
    const notebook = args?.notebook as NotebookDocumentDto;
    const saved = {
      ...notebook,
      updated_at: new Date().toISOString(),
    };
    const existingIndex = mockNotebooks.findIndex((entry) => entry.path === saved.path);
    if (existingIndex >= 0) {
      mockNotebooks = mockNotebooks.map((entry, index) => index === existingIndex ? saved : entry);
    } else {
      mockNotebooks = [...mockNotebooks, saved];
    }
    ledgerPut('notebook', saved.path, notebookText(saved), 'user', `Saved notebook ${saved.title}`);
    return cloneNotebook(saved) as any;
  }
  if (cmd === 'run_notebook_cell') {
    const request = args?.request as NotebookRunRequestDto;
    const targetCell = request.cells.find((cell) => cell.id === request.cell_id);
    if (!targetCell) {
      throw new Error(`Notebook cell not found: ${request.cell_id}`);
    }
    const sourceCells = request.cells.filter((cell) => cell.kind === 'code');
    const stdout = [`Executed ${targetCell.id}`, `Code cells in scope: ${sourceCells.length}`];
    return {
      cell_id: request.cell_id,
      success: true,
      stdout: stdout.join('\n'),
      stderr: '',
      finished_at: new Date().toISOString(),
    } as NotebookCellExecutionDto as any;
  }
  if (cmd === 'add_alert') {
    const id = args?.id as string;
    const rule = args?.ruleJson as string;
    mockAlertRules = [
      ...mockAlertRules.filter((existing) => existing.id !== id),
      { id, rule, enabled: true },
    ];
    ledgerPut('alert', id, alertRuleText(rule), 'user', `Created alert ${describeAlert(rule)}`);
    recordControl('alert.create', id, `Created alert ${describeAlert(rule)}`);
    return undefined as any;
  }
  if (cmd === 'remove_alert') {
    const ruleId = args?.ruleId as string;
    const before = mockAlertRules.length;
    const removedRule = mockAlertRules.find((rule) => rule.id === ruleId);
    mockAlertRules = mockAlertRules.filter((rule) => rule.id !== ruleId);
    if (mockAlertRules.length < before && removedRule) {
      ledgerTombstone('alert', ruleId, 'user', `Deleted alert ${describeAlert(removedRule.rule)}`);
      recordControl('alert.delete', ruleId, `Deleted alert ${describeAlert(removedRule.rule)}`);
    }
    return (mockAlertRules.length < before) as any;
  }
  if (cmd === 'get_alert_rules') return [...mockAlertRules] as any;
  if (cmd === 'list_broker_connections') {
    return [...mockBrokerConnections] as any;
  }
  if (cmd === 'set_broker_session') {
    const brokerId = args?.brokerId as string;
    const sessionToken = (args?.sessionToken as string | undefined)?.trim();

    if (!sessionToken) {
      recordControl('broker.session', brokerId, `Failed to set the ${brokerId} session`, false, 'Session token must not be empty');
      throw new Error('Session token must not be empty');
    }

    let updated: BrokerConnectionDto | undefined;
    mockBrokerConnections = mockBrokerConnections.map((connection) => {
      if (connection.broker_id !== brokerId) {
        return connection;
      }

      updated = {
        ...connection,
        authenticated: true,
        status: connection.mode === 'paper' ? 'ready' : 'connected',
        message: `${connection.display_name} is authenticated and ready for safe live data and account checks.`,
      };

      return updated;
    });

    if (!updated) {
      recordControl('broker.session', brokerId, `Failed to set the ${brokerId} session`, false, `Unknown broker: ${brokerId}`);
      throw new Error(`Unknown broker: ${brokerId}`);
    }

    // The token itself is never recorded.
    recordControl('broker.session', brokerId, `Set the ${brokerId} session`);
    return updated as any;
  }
  if (cmd === 'zerodha_login') {
    const requestToken = String(args?.requestToken ?? '').trim();
    if (!requestToken) {
      recordControl('broker.login', 'zerodha', 'Failed to log in to zerodha', false, 'Request token must not be empty');
      throw new Error('Request token must not be empty');
    }
    mockBrokerConnections = mockBrokerConnections.map((c) => (c.broker_id === 'zerodha'
      ? { ...c, authenticated: true, status: 'connected', message: `${c.display_name} is authenticated and ready for safe live data and account checks.` }
      : c));
    recordControl('broker.login', 'zerodha', 'Logged in to zerodha');
    return mockBrokerConnections.find((c) => c.broker_id === 'zerodha') as any;
  }
  if (cmd === 'clear_broker_session') {
    const brokerId = args?.brokerId as string;

    let updated: BrokerConnectionDto | undefined;
    mockBrokerConnections = mockBrokerConnections.map((connection) => {
      if (connection.broker_id !== brokerId) {
        return connection;
      }

      updated = connection.mode === 'paper'
        ? connection
        : {
            ...connection,
            authenticated: false,
            status: connection.configured ? 'auth_required' : 'not_configured',
            message: connection.configured
              ? `${connection.display_name} is configured for live connectivity. Paste a ${connection.token_field_label || 'session token'} to enable it.`
              : connection.message,
          };

      return updated;
    });

    if (!updated) {
      recordControl('broker.logout', brokerId, `Failed to clear the ${brokerId} session`, false, `Unknown broker: ${brokerId}`);
      throw new Error(`Unknown broker: ${brokerId}`);
    }

    recordControl('broker.logout', brokerId, `Cleared the ${brokerId} session`);
    return updated as any;
  }
  if (cmd === 'get_system_health') {
    return {
      adapters: buildMockHealthAdapters(),
      uptime_secs: Math.floor((Date.now() - performance.timeOrigin) / 1000),
      memory_usage_mb: 128,
      active_subscriptions: 5,
      open_orders: mockOrders.length,
      // The desktop app always sends 0 here.
      active_strategies: 0,
      // Web-mode test hook: what a spec wants health to answer instead.
      ...(globalThis as { __mockHealthPatch?: Partial<SystemHealthDto> }).__mockHealthPatch,
    } as any;
  }
  if (cmd === 'get_orders') {
    return [...mockOrders].sort((a, b) => b.created_at.localeCompare(a.created_at)) as any;
  }
  if (cmd === 'get_news' || cmd === 'search_news') {
    return buildMockNews(args?.symbol as string | undefined) as any;
  }
  if (cmd === 'list_news_feeds') {
    return [
      { name: 'CNBC Markets', url: 'https://www.cnbc.com/id/100003114/device/rss/rss.html', enabled: true },
      { name: 'MarketWatch Top Stories', url: 'https://feeds.marketwatch.com/marketwatch/topstories', enabled: true },
    ] as NewsFeedDto[] as any;
  }
  if (cmd === 'get_order_book') {
    return { ...buildMockOrderBook((args?.symbol as string) || 'RELIANCE.NS'), ...mockBookPatch } as any;
  }
  if (cmd === 'get_graph' || cmd === 'compute_correlations') {
    return buildMockGraph() as any;
  }
  if (cmd === 'run_scan') {
    const request = args?.request as ScanRequestDto | undefined;
    const universe = request?.symbols?.length ? request.symbols : ['RELIANCE.NS', 'TCS.NS', 'HDFCBANK.NS', 'INFY.NS', 'AAPL', 'MSFT', 'GOOGL'];
    const results = universe.map((symbol, i) => ({
      symbol,
      last_price: 140 + i * 37.5,
      change_pct: ((i % 5) - 1) * 1.3,
      volume: 800_000 + i * 120_000,
      matched_at: new Date().toISOString(),
    }));
    return {
      config_name: request?.name ?? 'Ad-hoc scan',
      scanned_count: universe.length,
      matched_count: results.length,
      results,
      completed_at: new Date().toISOString(),
    } as ScanOutputDto as any;
  }
  if (cmd === 'approve_copilot_tools') {
    return mockApproveTools((args?.keys as string[]) ?? []) as any;
  }
  if (cmd === 'copilot_chat') {
    // Test hooks: "SLOWREPLY" delays the answer; "LIVEORDER" (outside ask mode)
    // pauses once per turn id for approval, then answers on the replay.
    const message = String(args?.message ?? '');
    const mode = typeof args?.mode === 'string' ? args.mode : 'review';
    const turnId = String(args?.turnId ?? '');
    if (message.includes('SLOWREPLY')) await new Promise((r) => setTimeout(r, 800));
    const python = mockPythonReply(message, mode, turnId, {
      strategy: mockStrategySource,
      notebook: (path) => mockNotebooks.find((n) => n.path === path)?.cells.filter((c) => c.kind === 'code').map((c) => c.content).join('\n\n'),
      estimator: mockEstimatorSource,
    });
    if (python) return python as any;
    if (message.includes('LIVEORDER') && mode !== 'ask' && !mockApprovalPaused.has(turnId)) {
      mockApprovalPaused.add(turnId);
      return {
        reply: `[mock] mode=${mode}: paused for approval`,
        model: 'mock',
        provider: 'mock',
        mode,
        tool_calls: [],
        pending_approvals: [{ key: `mock-${turnId}`, name: 'place_order', detail: '[LIVE zerodha] BUY 1 RELIANCE.NS' }],
      } as CopilotReplyDto as any;
    }
    // "MAKESTRATEGY" acts like the real tool: the file is created through the same path as
    // window.__apexMock.createStrategyAsCopilot, so the IDE and activity log pick it up.
    const toolCalls: CopilotReplyDto['tool_calls'] = [];
    if (message.includes('MAKESTRATEGY')) {
      const hooks = (window as unknown as { __apexMock?: { createStrategyAsCopilot?: (name?: string) => string } }).__apexMock;
      const path = hooks?.createStrategyAsCopilot?.('copilot_strategy.py') ?? 'strategies/copilot_strategy.py';
      toolCalls.push({ name: 'save_strategy', detail: path, ok: true, artifact: { kind: 'strategy', id: path } });
    }
    // "MARKDOWN" returns formatted text, "RAWHTML" returns text containing HTML, "FAILREPLY" fails once per message text.
    let replyText = `[mock] mode=${mode}: ${message}`;
    if (message.includes('MARKDOWN')) {
      replyText = '# Plan\n\nUse **bold**, *italic* and `inline` code.\n\n- first item\n- second item\n\n1. one\n2. two\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```python\nprint("hi")\n```\n\n[docs](https://example.com/docs) and [bad](javascript:alert(1))';
    } else if (message.includes('RAWHTML')) {
      replyText = 'Before <img src=x onerror="window.__xss=1"> <b id="rawhtml-b">bold?</b> <script>window.__xss=1</script> after';
    }
    if (message.includes('FAILREPLY') && !mockApprovalPaused.has(`fail-${message}`)) {
      mockApprovalPaused.add(`fail-${message}`);
      throw new Error('mock request failed');
    }
    return {
      reply: replyText,
      model: 'mock',
      provider: 'mock',
      mode,
      tool_calls: toolCalls,
      pending_approvals: [],
    } as CopilotReplyDto as any;
  }

  console.log('[Mock IPC]', cmd, args);
  return {} as T;
}

function buildMockNews(symbolFilter?: string): NewsItemDto[] {
  const now = Date.now();
  const feed = [
    { headline: 'Sensex, Nifty hit fresh highs as IT stocks rally', source: 'CNBC Markets', symbols: ['TCS.NS', 'INFY.NS'], sentiment: 0.62 },
    { headline: 'Reliance Industries weighs new energy capex plan', source: 'MarketWatch Top Stories', symbols: ['RELIANCE.NS'], sentiment: 0.41 },
    { headline: 'Fed officials signal patience on rate cuts', source: 'CNBC Markets', symbols: ['AAPL', 'MSFT'], sentiment: -0.18 },
    { headline: 'Bitcoin steadies near highs; altcoins mixed', source: 'CoinDesk', symbols: ['BTC-USD', 'ETH-USD'], sentiment: 0.12 },
    { headline: 'HDFC Bank raises deposit rates amid liquidity push', source: 'MarketWatch Top Stories', symbols: ['HDFCBANK.NS'], sentiment: 0.35 },
    { headline: 'Alphabet unveils new AI accelerator roadmap', source: 'CNBC Markets', symbols: ['GOOGL'], sentiment: 0.55 },
  ];
  return feed
    .map((item, i) => ({
      id: `mock-news-${i}`,
      headline: item.headline,
      summary: `${item.headline} — extended coverage and analysis from ${item.source}.`,
      source: item.source,
      url: '',
      published: new Date(now - i * 11 * 60_000).toISOString(),
      symbols: item.symbols,
      sentiment: item.sentiment,
    }))
    .filter((item) => !symbolFilter || item.symbols.includes(symbolFilter));
}

function buildMockOrderBook(symbol: string): OrderBookDto {
  const mid = 150.0;
  const bids = Array.from({ length: 16 }, (_, i) => ({
    price: Number((mid - 0.02 - i * 0.03).toFixed(2)),
    quantity: 40 + ((i * 73 + symbol.length * 29) % 160),
  }));
  const asks = Array.from({ length: 16 }, (_, i) => ({
    price: Number((mid + 0.02 + i * 0.03).toFixed(2)),
    quantity: 40 + ((i * 97 + symbol.length * 31) % 160),
  }));
  return { symbol, source: 'synthetic', bids, asks };
}

function buildMockGraph(): GraphDto {
  const nodeIds = ['RELIANCE.NS', 'TCS.NS', 'HDFCBANK.NS', 'INFY.NS', 'AAPL', 'MSFT'];
  const nodes = nodeIds.map((id) => ({
    id,
    node_type: 'Instrument',
    label: id,
    symbol: id,
    properties: {},
  }));
  const edges = [
    { source: 'TCS.NS', target: 'INFY.NS', data: { edge_type: { CorrelatedWith: { coefficient: 0.82, window: '90d' } }, weight: 0.82, metadata: {} } },
    { source: 'AAPL', target: 'MSFT', data: { edge_type: { CorrelatedWith: { coefficient: 0.71, window: '90d' } }, weight: 0.71, metadata: {} } },
    { source: 'RELIANCE.NS', target: 'HDFCBANK.NS', data: { edge_type: { CorrelatedWith: { coefficient: 0.44, window: '90d' } }, weight: 0.44, metadata: {} } },
    { source: 'AAPL', target: 'RELIANCE.NS', data: { edge_type: { CorrelatedWith: { coefficient: -0.22, window: '90d' } }, weight: 0.22, metadata: {} } },
  ];
  return { nodes, edges };
}

export async function getQuote(s: string): Promise<QuoteDto> { return invoke<QuoteDto>('get_quote', { symbol: s }); }
export async function subscribeSymbols(s: string[]): Promise<void> { return invoke<void>('subscribe_symbols', { symbols: s }); }
export async function unsubscribeSymbols(s: string[]): Promise<void> { return invoke<void>('unsubscribe_symbols', { symbols: s }); }
export async function searchSymbols(query: string): Promise<SymbolSearchResultDto[]> { return invoke<SymbolSearchResultDto[]>('search_symbols', { query }); }
export async function placeOrder(r: NewOrderRequestDto, confirmationId?: string | null): Promise<string> {
  return invoke<string>('place_order', { request: r, confirmationId: confirmationId ?? null });
}
export async function previewOrder(r: NewOrderRequestDto): Promise<OrderPreviewDto> { return invoke<OrderPreviewDto>('preview_order', { request: r }); }
/** Ask what closing all or part of a position would do. Live brokers answer with the confirmation `closePosition` needs. */
export async function previewClosePosition(r: ClosePositionRequestDto): Promise<ClosePreviewDto> { return invoke<ClosePreviewDto>('preview_close_position', { request: r }); }
/** Close with a market order that can only reduce the position named. */
export async function closePosition(r: ClosePositionRequestDto, confirmationId?: string | null): Promise<string> {
  return invoke<string>('close_position', { request: r, confirmationId: confirmationId ?? null });
}
export async function getHoldings(brokerId: string): Promise<PositionDto[]> { return invoke<PositionDto[]>('get_holdings', { brokerId }); }
export async function cancelOrder(o: string, b: string): Promise<void> { return invoke<void>('cancel_order', { orderId: o, brokerId: b }); }
export async function getPositions(): Promise<PositionDto[]> { return invoke<PositionDto[]>('get_positions'); }
export async function getOpenOrders(): Promise<OrderDto[]> { return invoke<OrderDto[]>('get_open_orders'); }
export async function getAccountBalance(brokerId: string): Promise<AccountBalanceDto> { return invoke<AccountBalanceDto>('get_account_balance', { brokerId }); }
export async function getRiskStatus(): Promise<RiskStatusDto> { return invoke<RiskStatusDto>('get_risk_status'); }
export async function resetHalt(): Promise<void> { return invoke<void>('reset_halt'); }
export async function getHistoricalData(symbol: string, timeframe?: string, limit?: number): Promise<OHLCVDto[]> {
  return invoke<OHLCVDto[]>('get_historical_data', { symbol, timeframe, limit });
}
export async function getAppSettings(): Promise<AppSettingsDto> { return invoke<AppSettingsDto>('get_app_settings'); }
export async function saveAppSettings(request: AppSettingsUpdateDto): Promise<AppSettingsDto> {
  return invoke<AppSettingsDto>('save_app_settings', { request });
}
export async function listNotebooks(): Promise<NotebookSummaryDto[]> { return invoke<NotebookSummaryDto[]>('list_notebooks'); }
export async function loadNotebook(path: string): Promise<NotebookDocumentDto> {
  return invoke<NotebookDocumentDto>('load_notebook', { path });
}
export async function createNotebook(path: string): Promise<NotebookDocumentDto> {
  return invoke<NotebookDocumentDto>('create_notebook', { path });
}
export async function saveNotebook(notebook: NotebookDocumentDto): Promise<NotebookDocumentDto> {
  return invoke<NotebookDocumentDto>('save_notebook', { notebook });
}
export async function runNotebookCell(request: NotebookRunRequestDto): Promise<NotebookCellExecutionDto> {
  return invoke<NotebookCellExecutionDto>('run_notebook_cell', { request });
}
export async function listStrategyFiles(): Promise<StrategyFileDto[]> { return invoke<StrategyFileDto[]>('list_strategy_files'); }
export async function createStrategyFile(path: string, content?: string): Promise<StrategyFileDto> { return invoke<StrategyFileDto>('create_strategy_file', { path, content }); }
export async function saveStrategyFile(path: string, content: string): Promise<StrategyFileDto> { return invoke<StrategyFileDto>('save_strategy_file', { path, content }); }
/** Refused while the strategy has a running session. The history stays, so it can be restored. */
export async function deleteStrategyFile(path: string): Promise<boolean> { return invoke<boolean>('delete_strategy_file', { path }); }
/** Rename within the strategy's folder, keeping its history. Refused while it has a running session. */
export async function renameStrategyFile(path: string, newName: string): Promise<StrategyFileDto> { return invoke<StrategyFileDto>('rename_strategy_file', { path, newName }); }
/** Bring a version from anywhere in the strategy's history, earlier names included, back as its newest. */
export async function restoreStrategyVersion(path: string, fromPath: string, version: number): Promise<VersionDto> { return invoke<VersionDto>('restore_strategy_version', { path, fromPath, version }); }
/** What the ledger and the activity log hold about one strategy. */
export async function strategyRecord(path: string): Promise<StrategyRecordDto> { return invoke<StrategyRecordDto>('strategy_record', { path }); }
export async function runStrategyFile(path: string, params?: Record<string, unknown>): Promise<StrategyExecutionResultDto> { return invoke<StrategyExecutionResultDto>('run_strategy_file', { path, paramsJson: JSON.stringify(params ?? {}) }); }
export async function runStrategyBacktest(request: StrategyBacktestRequestDto): Promise<StrategyBacktestResultDto> { return invoke<StrategyBacktestResultDto>('run_strategy_backtest', { request }); }
export async function addAlert(i: string, r: string): Promise<void> { return invoke<void>('add_alert', { id: i, ruleJson: r }); }
export async function removeAlert(r: string): Promise<boolean> { return invoke<boolean>('remove_alert', { ruleId: r }); }
export async function getAlertRules(): Promise<AlertRuleDto[]> { return invoke<AlertRuleDto[]>('get_alert_rules'); }

// ML Workbench
export async function listMLModels(): Promise<MLModelDto[]> { return invoke<MLModelDto[]>('list_ml_models'); }
export async function getMlModel(modelId: string): Promise<ModelDetailDto> { return invoke<ModelDetailDto>('get_ml_model', { modelId }); }
export async function updateMlModel(modelId: string, patch: { displayName?: string; notes?: string; tags?: string[] }): Promise<ModelDetailDto> {
  return invoke<ModelDetailDto>('update_ml_model', { modelId, ...patch });
}
export async function modelSignalHistory(modelId: string, symbol: string, bars = 60): Promise<ModelSignalHistoryDto> {
  return invoke<ModelSignalHistoryDto>('model_signal_history', { modelId, symbol, bars });
}
export async function listFeatureCatalog(): Promise<FeatureDefDto[]> { return invoke<FeatureDefDto[]>('list_feature_catalog'); }
export async function buildDataset(request: BuildDatasetRequestDto): Promise<DatasetInfoDto> { return invoke<DatasetInfoDto>('build_dataset', { request }); }
export async function listDatasets(): Promise<DatasetInfoDto[]> { return invoke<DatasetInfoDto[]>('list_datasets'); }
export async function previewDataset(name: string): Promise<DatasetPreviewDto> { return invoke<DatasetPreviewDto>('preview_dataset', { name }); }
export async function deleteDataset(name: string): Promise<boolean> { return invoke<boolean>('delete_dataset', { name }); }
export async function listActivity(filter: { limit?: number; kind?: string; targetId?: string } = {}): Promise<ActivityDto[]> {
  return invoke<ActivityDto[]>('list_activity', filter);
}
export async function trainMLModel(r: MLTrainingRequestDto): Promise<MLTrainingResultDto> { return invoke<MLTrainingResultDto>('train_ml_model', { request: r }); }
export async function deleteMLModel(id: string): Promise<boolean> { return invoke<boolean>('delete_ml_model', { modelId: id }); }
export async function predictModelSignal(modelId: string, symbol: string): Promise<ModelSignalDto> { return invoke<ModelSignalDto>('predict_model_signal', { modelId, symbol }); }

// Automations — persisted scheduled model-signal trading rules
export async function listAutomations(): Promise<AutomationDto[]> { return invoke<AutomationDto[]>('list_automations'); }
export async function createAutomation(request: CreateAutomationDto): Promise<AutomationDto> { return invoke<AutomationDto>('create_automation', { request }); }
export async function deleteAutomation(id: string): Promise<boolean> { return invoke<boolean>('delete_automation', { id }); }
/** What switching a rule on would switch on, with the confirmation a live one needs. */
export async function previewEnableAutomation(id: string): Promise<AutomationPreviewDto> { return invoke<AutomationPreviewDto>('preview_enable_automation', { id }); }
/** Switching a live rule on needs the id from `previewEnableAutomation`; switching off needs nothing. */
export async function setAutomationEnabled(id: string, enabled: boolean, confirmationId?: string): Promise<boolean> { return invoke<boolean>('set_automation_enabled', { id, enabled, confirmationId }); }
export async function setAutomationShort(id: string, allow: boolean): Promise<AutomationDto> { return invoke<AutomationDto>('set_automation_short', { id, allow }); }

// Custom data and training
export async function checkExpression(expr: string, symbol: string, timeframe = 'd1'): Promise<ExpressionCheckDto> {
  return invoke<ExpressionCheckDto>('check_expression', { expr, symbol, timeframe });
}
export async function listSymbolData(symbols: string[], timeframe: string): Promise<SymbolDataDto[]> {
  return invoke<SymbolDataDto[]>('list_symbol_data', { symbols, timeframe });
}
/** Download history for a symbol into local storage so it can be used for training. */
export async function fetchSymbolHistory(symbol: string, timeframe: string, bars: number): Promise<SymbolDataDto> {
  return invoke<SymbolDataDto>('fetch_symbol_history', { symbol, timeframe, bars });
}
export async function listAlgorithms(): Promise<AlgorithmDto[]> { return invoke<AlgorithmDto[]>('list_algorithms'); }
export async function listEstimatorFiles(): Promise<EstimatorFileDto[]> { return invoke<EstimatorFileDto[]>('list_estimator_files'); }
export async function saveEstimatorFile(name: string, content: string): Promise<EstimatorFileDto> { return invoke<EstimatorFileDto>('save_estimator_file', { name, content }); }
export async function deleteEstimatorFile(name: string): Promise<boolean> { return invoke<boolean>('delete_estimator_file', { name }); }

// Immutable audit ledger
export async function ledgerHistory(kind: VersionedKind, id: string): Promise<VersionDto[]> { return invoke<VersionDto[]>('ledger_history', { kind, id }); }
export async function ledgerVersion(kind: VersionedKind, id: string, version: number): Promise<VersionContentDto> { return invoke<VersionContentDto>('ledger_version', { kind, id, version }); }
export async function ledgerObjects(kind: VersionedKind, includeDeleted = true): Promise<VersionedObjectDto[]> { return invoke<VersionedObjectDto[]>('ledger_objects', { kind, includeDeleted }); }
/** Brings an old version back as a NEW version (nothing is rewritten). */
export async function ledgerRestore(kind: VersionedKind, id: string, version: number): Promise<VersionDto> { return invoke<VersionDto>('ledger_restore', { kind, id, version }); }
export async function ledgerVerify(): Promise<LedgerVerifyDto> { return invoke<LedgerVerifyDto>('ledger_verify'); }
export async function ledgerStatus(): Promise<LedgerStatusDto> { return invoke<LedgerStatusDto>('ledger_status'); }
export async function listOrderEvents(filter: { orderId?: string; brokerId?: string; limit?: number } = {}): Promise<OrderEventDto[]> {
  return invoke<OrderEventDto[]>('list_order_events', filter);
}

// Algorithm recipes
export async function listRecipes(): Promise<RecipeDto[]> { return invoke<RecipeDto[]>('list_recipes'); }
export async function saveRecipe(recipe: RecipeDto): Promise<RecipeDto> { return invoke<RecipeDto>('save_recipe', { recipe }); }
export async function deleteRecipe(name: string): Promise<boolean> { return invoke<boolean>('delete_recipe', { name }); }
export async function validateRecipe(recipe: RecipeDto): Promise<RecipeCheckDto> { return invoke<RecipeCheckDto>('validate_recipe', { recipe }); }
export async function recipeBuildingBlocks(): Promise<BuildingBlocksDto> { return invoke<BuildingBlocksDto>('recipe_building_blocks'); }
/** Starter source for a custom estimator file (the backend owns the template text). */
export async function estimatorTemplate(): Promise<string> {
  const r = await invoke<unknown>('estimator_template');
  if (typeof r === 'string') return r;
  const o = r as { content?: unknown; template?: unknown } | null;
  return typeof o?.content === 'string' ? o.content : typeof o?.template === 'string' ? o.template : '';
}

// Broker connectivity
export async function listBrokerConnections(): Promise<BrokerConnectionDto[]> { return invoke<BrokerConnectionDto[]>('list_broker_connections'); }
export async function setBrokerSession(brokerId: string, sessionToken: string): Promise<BrokerConnectionDto> { return invoke<BrokerConnectionDto>('set_broker_session', { brokerId, sessionToken }); }
export async function clearBrokerSession(brokerId: string): Promise<BrokerConnectionDto> { return invoke<BrokerConnectionDto>('clear_broker_session', { brokerId }); }
export async function zerodhaLogin(requestToken: string): Promise<BrokerConnectionDto> { return invoke<BrokerConnectionDto>('zerodha_login', { requestToken }); }

// Health Monitor
export async function getSystemHealth(): Promise<SystemHealthDto> { return invoke<SystemHealthDto>('get_system_health'); }

// Orders — blotter
export async function getOrders(symbol?: string, limit?: number): Promise<OrderDto[]> {
  return invoke<OrderDto[]>('get_orders', { symbol, limit });
}

// News
/** Calls `handler` with every order update the app sends. Returns the unsubscribe function. */
export function subscribeOrderUpdates(handler: (order: OrderDto) => void): () => void {
  if (!IS_TAURI) {
    mockOrderListeners.add(handler);
    return () => { mockOrderListeners.delete(handler); };
  }
  let stop: (() => void) | null = null;
  let stopped = false;
  void import('@tauri-apps/api/event')
    .then(async ({ listen }) => {
      const unlisten = await listen<OrderDto>('order-update', ({ payload }) => { if (payload?.id) handler(payload); });
      if (stopped) unlisten();
      else stop = unlisten;
    })
    .catch(() => undefined);
  return () => { stopped = true; stop?.(); };
}

/** Calls `handler` with every alert the app fires; automation run reports arrive here too. Returns the unsubscribe function. */
export function subscribeAlertFired(handler: (alert: AlertDto) => void): () => void {
  if (!IS_TAURI) {
    mockAlertListeners.add(handler);
    return () => { mockAlertListeners.delete(handler); };
  }
  let stop: (() => void) | null = null;
  let stopped = false;
  void import('@tauri-apps/api/event')
    .then(async ({ listen }) => {
      const unlisten = await listen<AlertDto>('alert-fired', ({ payload }) => { if (payload?.rule_id) handler(payload); });
      if (stopped) unlisten();
      else stop = unlisten;
    })
    .catch(() => undefined);
  return () => { stopped = true; stop?.(); };
}

export async function modifyOrder(orderId: string, brokerId: string, newQuantity: number | null, newPrice: number | null): Promise<void> {
  return invoke<void>('modify_order', { orderId, newQuantity, newPrice, brokerId });
}
export async function listAdapterCapabilities(): Promise<AdapterCapabilities[]> { return invoke<AdapterCapabilities[]>('list_adapter_capabilities'); }

export async function getNews(limit?: number, symbol?: string): Promise<NewsItemDto[]> {
  return invoke<NewsItemDto[]>('get_news', { limit, symbol });
}
export async function searchNews(query: string, symbol?: string, limit?: number): Promise<NewsItemDto[]> {
  return invoke<NewsItemDto[]>('search_news', { query, symbol, limit });
}
export async function listNewsFeeds(): Promise<NewsFeedDto[]> { return invoke<NewsFeedDto[]>('list_news_feeds'); }

// Order book
export async function getOrderBook(symbol: string): Promise<OrderBookDto> {
  return invoke<OrderBookDto>('get_order_book', { symbol });
}

// Relationship graph
export async function getGraph(): Promise<GraphDto> { return invoke<GraphDto>('get_graph'); }
export async function computeCorrelations(symbols: string[], windowDays?: number): Promise<GraphDto> {
  return invoke<GraphDto>('compute_correlations', { symbols, windowDays });
}

// Market scanner
export async function runScan(request: ScanRequestDto): Promise<ScanOutputDto> {
  return invoke<ScanOutputDto>('run_scan', { request });
}

// AI Copilot (OpenRouter — desktop only)
/** `turnId` identifies one user turn; re-send the same id when replaying after an approval. */
export type CopilotMode = 'ask' | 'review' | 'agent';

export async function copilotChat(message: string, history?: CopilotMessageDto[], turnId?: string, mode?: CopilotMode): Promise<CopilotReplyDto> {
  return invoke<CopilotReplyDto>('copilot_chat', { message, history, turnId, mode });
}

export async function approveCopilotTools(keys: string[]): Promise<number> {
  return invoke<number>('approve_copilot_tools', { keys });
}

// Quant analytics (OpenBB-style)
export async function computeIndicator(
  symbol: string,
  indicator: string,
  timeframe?: string,
  params?: Record<string, number>,
): Promise<IndicatorResultDto> {
  return invoke<IndicatorResultDto>('compute_indicator', { symbol, indicator, timeframe, params });
}
export async function getQuantStats(symbol: string, timeframe?: string, window?: number): Promise<QuantStatsDto> {
  return invoke<QuantStatsDto>('get_quant_stats', { symbol, timeframe, window });
}
export async function getRegression(xSymbol: string, ySymbol: string, timeframe?: string): Promise<RegressionDto> {
  return invoke<RegressionDto>('get_regression', { xSymbol, ySymbol, timeframe });
}

export async function stopStrategyFile(path: string): Promise<void> { return invoke<void>('stop_strategy_file', { path }); }

export async function listStrategySessions(): Promise<string[]> { return invoke<string[]>('list_strategy_sessions'); }
export async function listStrategySessionDetails(): Promise<StrategySessionInfoDto[]> { return invoke<StrategySessionInfoDto[]>('list_strategy_session_details'); }

// Credential vault
export async function vaultStatus(): Promise<VaultStatusDto> { return invoke<VaultStatusDto>('vault_status'); }
export async function vaultInit(passphrase: string): Promise<VaultStatusDto> { return invoke<VaultStatusDto>('vault_init', { passphrase }); }
export async function vaultUnlock(passphrase: string): Promise<VaultStatusDto> { return invoke<VaultStatusDto>('vault_unlock', { passphrase }); }
export async function vaultLock(): Promise<VaultStatusDto> { return invoke<VaultStatusDto>('vault_lock'); }
export async function vaultChangePassphrase(oldPassphrase: string, newPassphrase: string): Promise<VaultStatusDto> {
  return invoke<VaultStatusDto>('vault_change_passphrase', { oldPassphrase, newPassphrase });
}
export async function importEnvCredentials(): Promise<EnvImportResultDto> { return invoke<EnvImportResultDto>('import_env_credentials'); }

// Adapter configuration
export async function listAdapterSchemas(): Promise<AdapterSchemaDto[]> { return invoke<AdapterSchemaDto[]>('list_adapter_schemas'); }
export async function getAdapterConfigs(): Promise<AdapterConfigDto[]> { return invoke<AdapterConfigDto[]>('get_adapter_configs'); }
export async function saveAdapterConfig(request: SaveAdapterConfigRequest): Promise<AdapterConfigDto> {
  return invoke<AdapterConfigDto>('save_adapter_config', { request });
}
export async function setAdapterEnabled(adapterId: string, enabled: boolean): Promise<AdapterConfigDto> {
  return invoke<AdapterConfigDto>('set_adapter_enabled', { adapterId, enabled });
}
export async function deleteAdapterConfig(adapterId: string): Promise<void> { return invoke<void>('delete_adapter_config', { adapterId }); }
export async function testAdapterConnection(adapterId: string): Promise<AdapterTestResultDto> {
  return invoke<AdapterTestResultDto>('test_adapter_connection', { adapterId });
}
export async function zerodhaLoginUrl(): Promise<string> { return invoke<string>('zerodha_login_url'); }

// Live trading safeguards
export async function getLiveStatus(): Promise<LiveStatusDto> { return invoke<LiveStatusDto>('get_live_status'); }
export async function setLiveArmed(armed: boolean): Promise<LiveStatusDto> { return invoke<LiveStatusDto>('set_live_armed', { armed }); }
export async function killSwitch(): Promise<KillSwitchResultDto> { return invoke<KillSwitchResultDto>('kill_switch'); }

// ChatGPT plan sign-in (Copilot)
export async function chatgptStatus(): Promise<ChatGptStatusDto> { return invoke<ChatGptStatusDto>('chatgpt_status'); }
export async function chatgptSignIn(): Promise<string> { return invoke<string>('chatgpt_sign_in'); }
export async function chatgptSignOut(): Promise<string> { return invoke<string>('chatgpt_sign_out'); }
export async function chatgptListModels(): Promise<ChatGptModelDto[]> { return invoke<ChatGptModelDto[]>('chatgpt_list_models'); }
export async function chatgptSetPreferences(useForCopilot?: boolean, model?: string): Promise<ChatGptStatusDto> {
  return invoke<ChatGptStatusDto>('chatgpt_set_preferences', { useForCopilot, model });
}
export async function openExternalUrl(url: string): Promise<void> {
  if (!IS_TAURI) { window.open(url, '_blank', 'noopener'); return; }
  return invoke<void>('open_external_url', { url });
}

// Data plugins: market data only; none of these can place an order.
export async function listPlugins(): Promise<PluginListDto> { return invoke<PluginListDto>('list_plugins'); }
export async function inspectPluginPackage(packageBase64: string): Promise<PluginPreviewDto> { return invoke<PluginPreviewDto>('inspect_plugin_package', { package: packageBase64 }); }
export async function installPlugin(request: PluginInstallRequestDto): Promise<PluginViewDto> { return invoke<PluginViewDto>('install_plugin', { request }); }
export async function setPluginEnabled(pluginId: string, enabled: boolean): Promise<PluginViewDto> { return invoke<PluginViewDto>('set_plugin_enabled', { pluginId, enabled }); }
export async function removePlugin(pluginId: string): Promise<void> { return invoke<void>('remove_plugin', { pluginId }); }
export async function resetPlugin(pluginId: string): Promise<PluginViewDto> { return invoke<PluginViewDto>('reset_plugin', { pluginId }); }
export async function savePluginSettings(pluginId: string, pollSeconds: number, settings: Record<string, string>): Promise<PluginViewDto> {
  return invoke<PluginViewDto>('save_plugin_settings', { pluginId, pollSeconds, settings });
}
export async function setPluginCredential(pluginId: string, handle: string, values: Record<string, string>): Promise<void> {
  return invoke<void>('set_plugin_credential', { pluginId, handle, values });
}
export async function clearPluginCredential(pluginId: string, handle: string): Promise<void> {
  return invoke<void>('clear_plugin_credential', { pluginId, handle });
}

// Per-ticker data feed choice
export async function getSymbolFeeds(symbols: string[]): Promise<SymbolFeedDto[]> { return invoke<SymbolFeedDto[]>('get_symbol_feeds', { symbols }); }
export async function setSymbolProvider(symbol: string, adapterId: string | null): Promise<void> {
  return invoke<void>('set_symbol_provider', { symbol, adapterId });
}

// Web-mode test hook: lets a spec act "as the Copilot" and watch the open panels refresh.
if (import.meta.env.DEV && typeof window !== 'undefined') {
  const hooks = ((window as unknown as { __apexMock?: Record<string, unknown> }).__apexMock ??= {});
  // Make the next vault unlock fail (the failure is recorded as an ok=false activity entry). The passphrase "wrong-passphrase" also fails.
  hooks.failNextVaultUnlock = () => { failNextVaultUnlock = true; };
  hooks.createStrategyAsCopilot = (name = 'copilot_strategy.py', content?: string) => writeStrategyAsCopilot(name, content);
  hooks.pythonRuns = () => [...mockPythonRuns];
  hooks.createAutomationAsCopilot = (name = 'Copilot automation', modelId = '') => {
    const id = `auto_${mockAutomations.length + 1}`;
    mockAutomations.push({
      id, name, kind: 'model_signal', symbol: 'RELIANCE.NS', model_id: modelId, interval_secs: 300, quantity: 1, threshold: 0.5,
      broker_id: 'paper', enabled: true, created_at: new Date().toISOString(), last_run_at: null, last_result: null, orders_today: 0, allow_short: false,
    });
    ledgerPut('automation', id, automationText(mockAutomations[mockAutomations.length - 1]), 'copilot', `Created automation ${name}`);
    recordMockActivity('copilot', 'automation.create', 'automation', id, `Created automation ${name}`);
    return id;
  };
  // Orders that reach an outcome on their own, as a broker's would.
  const outcome = (symbol: string, status: 'Filled' | 'Rejected', reason: string | null) => {
    const now = new Date().toISOString();
    mockOrders.push({
      id: `mock-${mockOrders.length + 1}-${symbol}`, symbol, side: 'Buy', order_type: 'Market', quantity: 1, price: null, stop_price: null,
      status, rejection_reason: reason, filled_qty: status === 'Filled' ? 1 : 0, avg_price: status === 'Filled' ? 150.2 : 0,
      created_at: now, updated_at: now, broker_id: 'paper', source: 'mock',
    });
    emitMockOrder(mockOrders[mockOrders.length - 1]);
  };
  // Trade specs: replace the order book, send an event without storing it, disarm from outside the UI.
  hooks.setMockOrders = (orders: OrderDto[]) => { mockOrders.splice(0, mockOrders.length, ...orders); };
  hooks.emitOrderUpdate = (order: OrderDto) => emitMockOrder(order);
  hooks.disarm = () => { mockLive.armed = false; mockConfirmations.clear(); };
  hooks.forgetConfirmations = () => mockConfirmations.clear();
  hooks.setMockConfirmationTtl = (secs: number) => { mockConfirmationTtlSecs = secs; };
  hooks.rejectOrder = (symbol: string, reason: string) => outcome(symbol, 'Rejected', reason);
  hooks.fillOrder = (symbol: string) => outcome(symbol, 'Filled', null);
  hooks.writeStrategyAsCopilot = (name: string, content: string) => writeStrategyAsCopilot(name, content);
  // Backtest specs: change what the sample backtest says.
  hooks.setMockBacktest = (patch: MockBacktestPatch) => setMockBacktest(patch);
  // Shorting specs: replace the mock positions, and say whether a broker can hold short positions.
  // Place a paper order as a given source (automation / strategy / copilot / manual): the same path the order ticket uses.
  hooks.placeOrderAs = (tag: string | null, overrides: Partial<NewOrderRequestDto> = {}) =>
    invoke<string>('place_order', { request: { symbol: 'RELIANCE.NS', side: 'BUY', order_type: 'Market', quantity: 1, price: null, stop_price: null, broker_id: 'paper', tag, ...overrides }, confirmationId: null });
  hooks.setMockPositions = (positions: PositionDto[]) => { mockPositions.splice(0, mockPositions.length, ...positions); };
  // Plugin specs: say what a plugin's thread would have reported, or break the list.
  hooks.patchMockPlugin = patchMockPlugin;
  // Alert and order book specs: fire an alert as the engine does, and change what the book answers.
  hooks.fireAlert = (ruleId: string, message: string, severity = 'Warning') => mockAlertListeners.forEach((listener) => listener({ rule_id: ruleId, message, severity }));
  hooks.setMockOrderBook = (patch: Partial<OrderBookDto> | null) => { mockBookPatch = patch; };
  // Connection specs: change what one broker connection says, such as before it is set up.
  hooks.setBrokerConnection = (brokerId: string, patch: Partial<BrokerConnectionDto>) => {
    mockBrokerConnections = mockBrokerConnections.map((c) => (c.broker_id === brokerId ? { ...c, ...patch } : c));
  };
  // Run specs: replace the strategy sessions and the automation rules.
  hooks.setMockSessions = setMockSessions;
  hooks.setMockAutomations = (rules: AutomationDto[]) => { mockAutomations = rules.map((r) => ({ ...r })); };
  hooks.setBrokerCanShort = (brokerId: string, canShort: boolean) => {
    const broker = mockBrokerConnections.find((b) => b.broker_id === brokerId);
    if (broker) broker.can_short = canShort;
  };
}
