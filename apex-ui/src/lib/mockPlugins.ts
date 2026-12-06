/**
 * Web-mode mock of the data plugin commands. It holds the browser build to the desktop app's rules:
 * a real package is read and its Ed25519 signature checked, there is no unsigned path, trust is
 * explicit, the grant is kept as given, credentials need an unlocked vault, and a plugin can take
 * no order. Nothing is run: what a plugin's thread would report can be set by a spec.
 */
import { recordMockActivity } from './mockMl';
import type {
  AdapterCapabilities, FeedOptionDto, PluginCredentialAskDto, PluginGrantDto, PluginInstallRequestDto, PluginLimitsDto,
  PluginListDto, PluginNetworkGrantDto, PluginPreviewDto, PluginState, PluginViewDto, VaultStatusDto,
} from './types';

export interface PluginMockEnv {
  vault: () => VaultStatusDto['status'];
  /** Return every ticker pinned to a feed to automatic. */
  unpin: (feedId: string) => void;
  pinned: (feedId: string) => string[];
}

interface Manifest {
  id: string;
  name: string;
  version: string;
  publisher: string;
  description: string;
  license: string;
  api: string;
  tier: string;
  kinds: string[];
  market_data: { snapshot: boolean; poll: boolean; timeframes: string[] };
  network: PluginNetworkGrantDto[];
  credentials: PluginCredentialAskDto[];
  limits: PluginLimitsDto;
}

type Runtime = Partial<Pick<PluginViewDto, 'state' | 'message' | 'faults' | 'denied' | 'denials' | 'logs' | 'rejected'>>;

interface Record_ {
  manifest: Manifest;
  key: string;
  sha256: string;
  enabled: boolean;
  grant: PluginGrantDto;
  settings: Record<string, string>;
  poll_seconds: number;
  /** Credential handle to the hosts its stored value was typed for. */
  stored: Record<string, string[]>;
  runtime: Runtime;
  installed_at: string;
  updated_at: string;
}

const records = new Map<string, Record_>();
const trusted = new Set<string>();
let listProblem: string | null = null;

const DEFAULT_LIMITS: PluginLimitsDto = {
  memory_bytes: 32 << 20, fuel_per_call: 200_000_000, call_timeout_ms: 5000, http_requests_per_call: 8,
  http_requests_per_minute: 120, response_bytes: 4 << 20, events_per_call: 10_000,
};
const CEILING: PluginLimitsDto = {
  memory_bytes: 256 << 20, fuel_per_call: 10_000_000_000, call_timeout_ms: 30_000, http_requests_per_call: 64,
  http_requests_per_minute: 600, response_bytes: 16 << 20, events_per_call: 100_000,
};
const LIMIT_WORDS: [keyof PluginLimitsDto, string][] = [
  ['memory_bytes', 'bytes of memory'], ['fuel_per_call', 'fuel a call'], ['call_timeout_ms', 'milliseconds a call'],
  ['http_requests_per_call', 'requests a call'], ['http_requests_per_minute', 'requests a minute'],
  ['response_bytes', 'bytes in a response'], ['events_per_call', 'items a call'],
];

const feedId = (id: string) => `plugin:${id}`;
const label = (name: string) => `${name} (plugin)`;
const isLoopback = (host: string) => ['localhost', '127.0.0.1', '[::1]'].includes(host);
const hex = (bytes: Uint8Array) => [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');
const sha256 = async (bytes: Uint8Array<ArrayBuffer>) => hex(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)));
const refuse = (reason: string): never => { throw new Error(`This file cannot be installed: ${reason}.`); };

/** The part of TOML a plugin manifest uses: tables, arrays of tables, and one-line values. */
function parseToml(text: string): Record<string, any> {
  const root: Record<string, any> = {};
  let table = root;
  const bad = () => refuse('the manifest cannot be read');
  for (const raw of text.split('\n')) {
    const line = raw.replace(/("(?:[^"\\]|\\.)*")|#.*$/g, (_, quoted) => quoted ?? '').trim();
    if (!line) continue;
    const header = /^(\[\[?)([a-z_.]+)\]\]?$/.exec(line);
    if (header) {
      const path = header[2].split('.');
      let at = root;
      path.slice(0, -1).forEach((part) => { at = (at[part] ??= {}); });
      const last = path[path.length - 1];
      if (header[1] === '[[') { (at[last] ??= []).push((table = {})); } else table = (at[last] ??= {});
      continue;
    }
    const pair = /^([a-z0-9_]+)\s*=\s*(.+)$/.exec(line);
    if (!pair) bad();
    try {
      table[pair![1]] = JSON.parse(pair![2].replace(/,\s*\]$/, ']'));
    } catch {
      bad();
    }
  }
  return root;
}

function readManifest(text: string): Manifest {
  const raw = parseToml(text);
  const known = ['manifest_version', 'id', 'name', 'version', 'publisher', 'description', 'license', 'api', 'tier', 'kinds', 'market_data', 'permissions', 'limits'];
  if (Object.keys(raw).some((k) => !known.includes(k))) refuse('the manifest cannot be read');
  if (raw.manifest_version !== 1) refuse(`manifest version ${raw.manifest_version} is not supported`);
  for (const field of ['id', 'name', 'version', 'publisher', 'api', 'tier']) if (typeof raw[field] !== 'string') refuse(`the manifest has no ${field}`);
  if (!raw.id.startsWith(`${raw.publisher}.`)) refuse('id: "<publisher>.<name>"');
  const network: PluginNetworkGrantDto[] = (raw.permissions?.network ?? []).map((p: any) => {
    if (!(p.methods ?? []).every((m: string) => m === 'GET' || m === 'HEAD')) refuse('the manifest cannot be read: unknown method');
    return {
      host: p.host, ...(p.port ? { port: p.port } : {}), ...(p.scheme && p.scheme !== 'https' ? { scheme: p.scheme } : {}),
      methods: p.methods, paths: p.paths,
    };
  });
  const credentials: PluginCredentialAskDto[] = (raw.permissions?.credentials ?? []).map((c: any) => ({
    name: c.name, description: c.description ?? '', fields: c.fields, hosts: c.hosts, optional: Boolean(c.optional),
  }));
  if (credentials.some((c) => !c.hosts.every((h) => network.some((p) => p.host === h)))) refuse('hosts must be named in the network permissions');
  const limits = { ...DEFAULT_LIMITS, ...(raw.limits ?? {}) } as PluginLimitsDto;
  LIMIT_WORDS.forEach(([key]) => { limits[key] = Math.min(limits[key], CEILING[key]); });
  return {
    id: raw.id, name: raw.name, version: raw.version, publisher: raw.publisher, description: raw.description ?? '',
    license: raw.license ?? '', api: raw.api, tier: raw.tier, kinds: raw.kinds ?? [],
    market_data: { snapshot: false, poll: false, timeframes: [], ...(raw.market_data ?? {}) }, network, credentials, limits,
  };
}

/** Takes a `.apexplug` file apart and checks its signature, as `apex_plugin::package` does. */
async function readSigned(text: unknown): Promise<{ manifest: Manifest; key: string; sha256: string; size: number }> {
  let bytes: Uint8Array<ArrayBuffer>;
  try {
    bytes = Uint8Array.from(atob(String(text)), (c) => c.charCodeAt(0));
  } catch {
    throw new Error('The file could not be read.');
  }
  const ascii = (from: number, to: number) => String.fromCharCode(...bytes.subarray(from, to));
  if (bytes.length < 16 || ascii(0, 8) !== 'APEXPKG1') refuse('not a plugin package');
  const view = new DataView(bytes.buffer, bytes.byteOffset);
  const manifestLength = view.getUint32(8, true);
  const componentLength = view.getUint32(12, true);
  const end = 16 + manifestLength + componentLength;
  if (manifestLength > 64 * 1024 || componentLength > 16 << 20) refuse('it is larger than a package may be');
  if (end > bytes.length) refuse('the package ends before its contents do');
  if (end === bytes.length) refuse('the package is not signed');
  if (bytes.length - end !== 104 || ascii(end, end + 8) !== 'APEXSIG1') refuse('there are unexpected bytes after the package');
  const publicKey = bytes.slice(end + 8, end + 40);
  const domain = new TextEncoder().encode('apex-plugin/package/v1\0');
  const signed = new Uint8Array(domain.length + end);
  signed.set(domain);
  signed.set(bytes.subarray(0, end), domain.length);
  let intact = false;
  try {
    const key = await crypto.subtle.importKey('raw', publicKey, { name: 'Ed25519' }, false, ['verify']);
    intact = await crypto.subtle.verify({ name: 'Ed25519' }, key, bytes.slice(end + 40), signed);
  } catch {
    intact = false;
  }
  if (!intact) refuse('the signature does not match the contents');
  if (hex(bytes.subarray(16 + manifestLength, 16 + manifestLength + 8)) !== '0061736d0d000100') refuse('the code is not a WebAssembly component');
  const manifest = readManifest(new TextDecoder().decode(bytes.subarray(16, 16 + manifestLength)));
  return { manifest, key: hex(publicKey), sha256: await sha256(bytes), size: bytes.length };
}

async function fingerprint(key: string) {
  const digest = await sha256(Uint8Array.from(key.match(/../g) ?? [], (pair) => parseInt(pair, 16)));
  return `SHA256:${(digest.match(/.{1,4}/g) ?? []).join(' ')}`;
}

function problemOf(manifest: Manifest, key: string): string | null {
  if (manifest.tier !== 'wasm') return 'Only sandboxed WebAssembly plugins can be installed.';
  if (manifest.kinds.length !== 1 || manifest.kinds[0] !== 'market_data') return 'Only market data plugins can be installed. No plugin can place an order.';
  if (!/^0\.1\.\d+$/.test(manifest.api) || manifest.api !== '0.1.0') return `It was built for plugin API ${manifest.api}; this app implements 0.1.0.`;
  if (manifest.network.some((p) => isLoopback(p.host))) return 'It asks for access to this machine, which APEX does not allow.';
  if (!manifest.market_data.snapshot && !manifest.market_data.poll) return 'It offers no quotes APEX can ask for. Streams are not supported yet.';
  const installed = records.get(manifest.id);
  if (installed && installed.key !== key) return 'The installed copy was signed with another key. Remove it first if you mean to replace it.';
  return null;
}

const covers = (granted: PluginNetworkGrantDto[], asked: PluginNetworkGrantDto, method: string, path: string) => granted.some((g) =>
  g.host === asked.host && (g.scheme ?? 'https') === (asked.scheme ?? 'https') && g.port === asked.port && g.methods.includes(method as 'GET')
  && g.paths.some((mine) => (mine.endsWith('/*') ? path.startsWith(mine.slice(0, -1)) : mine === path)));

/** What `manifest` asks for that `grant` does not cover. */
function missing(grant: PluginGrantDto, manifest: Manifest): string[] {
  const out: string[] = [];
  for (const asked of manifest.network) {
    for (const method of asked.methods) {
      for (const path of asked.paths) {
        if (!covers(grant.network, asked, method, path)) out.push(`${method} ${asked.scheme ?? 'https'}://${asked.host}:${asked.port ?? 443}${path}`);
      }
    }
  }
  for (const asked of manifest.credentials) {
    const hosts = grant.credentials[asked.name];
    if (hosts) out.push(...asked.hosts.filter((h) => !hosts.includes(h)).map((h) => `sending credential ${asked.name} to ${h}`));
    else if (!asked.optional) out.push(`credential ${asked.name}`);
  }
  return out;
}

function asksMore(record: Record_, manifest: Manifest): string[] {
  const more = missing(record.grant, manifest);
  manifest.credentials.filter((c) => c.optional && !record.grant.credentials[c.name])
    .forEach((c) => more.push(`optionally, credential ${c.name} sent to ${c.hosts.join(', ')}`));
  LIMIT_WORDS.forEach(([key, words]) => {
    const before = record.manifest.limits[key];
    if (manifest.limits[key] > before) more.push(`up to ${manifest.limits[key]} ${words} (granted ${before})`);
  });
  return more;
}

function grantOf(manifest: Manifest): PluginGrantDto {
  return { network: manifest.network, credentials: Object.fromEntries(manifest.credentials.map((c) => [c.name, c.hosts])) };
}

async function preview(text: unknown): Promise<PluginPreviewDto> {
  if (listProblem) throw new Error(listProblem);
  const { manifest, key, sha256: hash, size } = await readSigned(text);
  const installed = records.get(manifest.id);
  const known = [...trusted].filter((entry) => entry.startsWith(`${manifest.publisher}=`));
  const parts = (v: string) => v.split('.').map(Number);
  const older = (a: string, b: string) => parts(a).reduce((verdict, n, i) => verdict || Math.sign(n - parts(b)[i]), 0) < 0;
  return {
    sha256: hash, size, id: manifest.id, name: manifest.name, version: manifest.version, publisher: manifest.publisher,
    description: manifest.description, license: manifest.license, api: manifest.api, publisher_key: key,
    fingerprint: await fingerprint(key),
    trust: trusted.has(`${manifest.publisher}=${key}`) ? 'trusted' : known.length > 0 ? 'new_key' : 'new_publisher',
    network: manifest.network.map((p) => ({ scheme: p.scheme ?? 'https', host: p.host, port: p.port ?? (p.scheme === 'http' ? 80 : 443), methods: p.methods, paths: p.paths })),
    credentials: manifest.credentials, limits: manifest.limits, timeframes: manifest.market_data.timeframes, requested: grantOf(manifest),
    installed: installed ? {
      version: installed.manifest.version, same_key: installed.key === key,
      change: older(manifest.version, installed.manifest.version) ? 'older' : manifest.version === installed.manifest.version ? 'reinstall' : 'update',
      asks_more: asksMore(installed, manifest),
    } : null,
    problem: problemOf(manifest, key),
  };
}

async function viewOf(record: Record_, env: PluginMockEnv): Promise<PluginViewDto> {
  const { manifest, runtime } = record;
  const id = feedId(manifest.id);
  const symbols = record.enabled ? env.pinned(id).filter((s) => !runtime.rejected?.some((r) => r.symbol === s)) : [];
  const state: PluginState = !record.enabled ? 'disabled' : runtime.state ?? (symbols.length > 0 ? 'running' : 'idle');
  return {
    id: manifest.id, feed_id: id, name: manifest.name, version: manifest.version, publisher: manifest.publisher,
    description: manifest.description, publisher_key: record.key, fingerprint: await fingerprint(record.key), sha256: record.sha256,
    enabled: record.enabled, state, message: record.enabled ? runtime.message ?? null : null,
    last_ok_at: state === 'running' ? new Date().toISOString() : null, symbols,
    rejected: runtime.rejected ?? [], faults: runtime.faults ?? 0, requests: symbols.length, denied: runtime.denied ?? runtime.denials?.length ?? 0,
    denials: runtime.denials ?? [], logs: runtime.logs ?? [], grant: record.grant, limits: manifest.limits, timeframes: manifest.market_data.timeframes,
    credentials: manifest.credentials.map((c) => {
      const stored = record.stored[c.name];
      const released = stored && c.hosts.every((h) => stored.includes(h));
      return { ...c, granted: Boolean(record.grant.credentials[c.name]), stored: !stored ? 'none' as const : released ? 'set' as const : 'needs_reentry' as const };
    }),
    settings: record.settings, poll_seconds: record.poll_seconds, installed_at: record.installed_at, updated_at: record.updated_at,
  };
}

const installedRecord = (id: unknown): Record_ => {
  if (listProblem) throw new Error(listProblem);
  const record = records.get(String(id));
  if (!record) throw new Error(`No plugin ${String(id)} is installed.`);
  return record;
};

function unlocked(env: PluginMockEnv, what: string) {
  const status = env.vault();
  if (status === 'locked') throw new Error(`The vault is locked. Unlock it to ${what}.`);
  if (status === 'uninitialized') throw new Error(`There is no credential vault yet. Create the vault to ${what}.`);
}

function audit(action: string, id: string, summary: string, ok = true, details: string | null = null) {
  recordMockActivity('user', action, 'system', id, summary, ok, details);
}

async function install(request: PluginInstallRequestDto, env: PluginMockEnv): Promise<PluginViewDto> {
  if (listProblem) throw new Error(listProblem);
  const { manifest, key, sha256: hash } = await readSigned(request.package);
  if (hash !== request.sha256) throw new Error('This is not the file that was shown. Choose it again.');
  if (key !== request.publisher_key) throw new Error('The package is signed with another key than the one shown.');
  const trustKey = `${manifest.publisher}=${key}`;
  const newlyTrusted = !trusted.has(trustKey);
  if (newlyTrusted && !request.trust_publisher) throw new Error(`Installing needs your trust in the key of ${manifest.publisher}. Nothing was installed.`);
  const problem = problemOf(manifest, key);
  if (problem) throw new Error(problem);
  const asked = grantOf(manifest);
  for (const permission of request.grant.network) {
    if (missing(asked, { ...manifest, network: [permission], credentials: [] }).length > 0) throw new Error(`The grant includes access to ${permission.host} that the plugin does not ask for.`);
  }
  for (const [handle, hosts] of Object.entries(request.grant.credentials)) {
    const declared = manifest.credentials.find((c) => c.name === handle);
    if (!declared || !hosts.every((h) => declared.hosts.includes(h))) throw new Error(`The grant includes a use of credential ${handle} that the plugin does not ask for.`);
  }
  const lacking = missing(request.grant, manifest);
  if (lacking.length > 0) throw new Error(`These were not granted: ${lacking.join('; ')}.`);
  const previous = records.get(manifest.id);
  const now = new Date().toISOString();
  const record: Record_ = {
    manifest, key, sha256: hash, enabled: previous?.enabled ?? true, grant: structuredClone(request.grant),
    settings: previous?.settings ?? {}, poll_seconds: previous?.poll_seconds ?? 5, stored: previous?.stored ?? {},
    runtime: {}, installed_at: previous?.installed_at ?? now, updated_at: now,
  };
  records.set(manifest.id, record);
  trusted.add(trustKey);
  if (newlyTrusted) audit('plugin.trust', manifest.id, `Trusted a key of publisher ${manifest.publisher}`, true, await fingerprint(key));
  audit('plugin.install', manifest.id, previous ? `Updated plugin ${manifest.id} from ${previous.manifest.version} to ${manifest.version}` : `Installed plugin ${manifest.id} ${manifest.version}`, true, `sha256=${hash}`);
  audit('plugin.grant', manifest.id, `Granted plugin ${manifest.id} its permissions`, true, request.grant.network.map((p) => `${p.host} ${p.paths.join(' ')}`).join('; '));
  return viewOf(record, env);
}

async function run(cmd: string, args: Record<string, unknown>, env: PluginMockEnv): Promise<unknown> {
  switch (cmd) {
    case 'list_plugins': {
      const plugins = listProblem ? [] : await Promise.all([...records.values()].map((r) => viewOf(r, env)));
      return { plugins, vault_unlocked: env.vault() === 'unlocked', vault_initialized: env.vault() !== 'uninitialized', problem: listProblem } satisfies PluginListDto;
    }
    case 'inspect_plugin_package':
      return preview(args.package);
    case 'install_plugin':
      try {
        return await install(args.request as PluginInstallRequestDto, env);
      } catch (error) {
        audit('plugin.install', 'plugins', 'Refused to install a package', false, error instanceof Error ? error.message : String(error));
        throw error;
      }
    case 'set_plugin_enabled': {
      const record = installedRecord(args.pluginId);
      record.enabled = Boolean(args.enabled);
      record.runtime = {};
      audit(record.enabled ? 'plugin.enable' : 'plugin.disable', record.manifest.id, `${record.enabled ? 'Enabled' : 'Disabled'} plugin ${record.manifest.id}`);
      return viewOf(record, env);
    }
    case 'reset_plugin': {
      const record = installedRecord(args.pluginId);
      if (!record.enabled) throw new Error('Enable the plugin first.');
      record.runtime = {};
      audit('plugin.reset', record.manifest.id, `Reset plugin ${record.manifest.id} after faults`);
      return viewOf(record, env);
    }
    case 'save_plugin_settings': {
      const record = installedRecord(args.pluginId);
      const seconds = Number(args.pollSeconds);
      const settings = args.settings as Record<string, string>;
      if (!Number.isInteger(seconds) || seconds < 2 || seconds > 3600) throw new Error('Ask every 2 to 3600 seconds.');
      const bad = Object.keys(settings).find((k) => !/^[a-z0-9_]{1,32}$/.test(k));
      if (bad !== undefined) throw new Error(`\`${bad}\` is not a setting name: lower case letters, digits and _.`);
      record.poll_seconds = seconds;
      record.settings = { ...settings };
      audit('plugin.settings', record.manifest.id, `Saved settings of plugin ${record.manifest.id}`);
      return viewOf(record, env);
    }
    case 'set_plugin_credential': {
      const record = installedRecord(args.pluginId);
      const handle = String(args.handle);
      const values = args.values as Record<string, string>;
      const declared = record.manifest.credentials.find((c) => c.name === handle);
      if (!declared) throw new Error(`The plugin has no credential ${handle}.`);
      if (!record.grant.credentials[handle]) throw new Error(`Credential ${handle} was not granted. Install the package again to grant it.`);
      unlocked(env, 'store plugin credentials');
      const unknown = Object.keys(values).find((k) => !declared.fields.includes(k));
      if (unknown) throw new Error(`\`${unknown}\` is not a field of credential ${handle}.`);
      for (const [field, value] of Object.entries(values)) if (value.trim().length < 6 || value.length > 4096) throw new Error(`${field} must be 6 to 4096 characters.`);
      const absent = declared.fields.find((f) => !(f in values));
      if (absent) throw new Error(`${absent} is missing.`);
      // Only that a value is held, and for which hosts: the mock keeps no secret.
      record.stored[handle] = [...declared.hosts];
      audit('plugin.credential', record.manifest.id, `Stored credential ${handle} of plugin ${record.manifest.id}`);
      return undefined;
    }
    case 'clear_plugin_credential': {
      const record = installedRecord(args.pluginId);
      unlocked(env, 'remove plugin credentials');
      delete record.stored[String(args.handle)];
      audit('plugin.credential', record.manifest.id, `Removed credential ${String(args.handle)} of plugin ${record.manifest.id}`);
      return undefined;
    }
    case 'remove_plugin': {
      const record = installedRecord(args.pluginId);
      if (Object.keys(record.stored).length > 0) unlocked(env, 'remove the plugin and its stored credentials');
      records.delete(record.manifest.id);
      const key = `${record.manifest.publisher}=${record.key}`;
      if (![...records.values()].some((r) => `${r.manifest.publisher}=${r.key}` === key)) trusted.delete(key);
      env.unpin(feedId(record.manifest.id));
      audit('plugin.remove', record.manifest.id, `Removed plugin ${record.manifest.id}`);
      return undefined;
    }
    default:
      return undefined;
  }
}

const COMMANDS = ['list_plugins', 'inspect_plugin_package', 'install_plugin', 'set_plugin_enabled', 'reset_plugin', 'save_plugin_settings', 'set_plugin_credential', 'clear_plugin_credential', 'remove_plugin'];

export async function handlePluginMock(cmd: string, args: Record<string, unknown> | undefined, env: PluginMockEnv): Promise<{ value: unknown } | null> {
  if (!COMMANDS.includes(cmd)) return null;
  return { value: structuredClone(await run(cmd, args ?? {}, env)) };
}

const enabled = () => [...records.values()].filter((r) => r.enabled);
const stopped = (r: Record_) => r.runtime.state === 'faulted' || r.runtime.state === 'unusable';

/** Each enabled plugin as an adapter: market data, and never orders. */
export function mockPluginCapabilities(): AdapterCapabilities[] {
  return enabled().map(({ manifest }) => ({
    id: feedId(manifest.id), display_name: label(manifest.name), short_name: 'PL', maturity: 'experimental' as const, asset_classes: [], configurable: false,
    market_data: { feed_id: feedId(manifest.id), feed_name: label(manifest.name), quality: 'plugin' as const, depth: false },
    execution: null, shorting: { supported: false, enabled: false },
    live_order_entry: { allowed: false, blocked_reason: `Live orders are disabled for ${label(manifest.name)}: plugins supply data and take no orders.` },
  }));
}

export function mockPluginFeedOptions(symbol: string): FeedOptionDto[] {
  return enabled().map((record) => {
    const unknown = record.runtime.rejected?.some((r) => r.symbol === symbol) ?? false;
    const reason = record.runtime.state === 'faulted' ? 'Stopped after repeated faults. Reset it under Settings > Market data.'
      : record.runtime.state === 'unusable' ? 'Cannot run. See Settings > Market data.'
        : unknown ? 'The plugin does not know this symbol.' : null;
    return { adapter_id: feedId(record.manifest.id), name: label(record.manifest.name), quality: 'plugin', supports: !unknown, ready: !stopped(record), unavailable_reason: reason };
  });
}

/** The plugin feed pricing a ticker, by name, if the ticker is pinned to one that is enabled. */
export function mockPluginPricing(pinned: string | undefined): string | null {
  const record = enabled().find((r) => feedId(r.manifest.id) === pinned);
  return record ? label(record.manifest.name) : null;
}

/** Spec hook: what a plugin's thread would report, or an unreadable list when `id` is null. */
export function patchMockPlugin(id: string | null, patch: Runtime | string | null) {
  if (id === null) {
    listProblem = typeof patch === 'string' ? patch : null;
    return;
  }
  const record = records.get(id);
  if (record && patch && typeof patch !== 'string') record.runtime = patch;
}
