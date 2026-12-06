import type { PluginLimitsDto, PluginState, PluginViewDto } from '../../lib/types';
import type { Tone } from '../app/StatusLabel';

/** The name a plugin goes by everywhere, as the app writes its feed: the mark is part of it. */
export const pluginLabel = (name: string) => `${name} (plugin)`;

export const STATES: Record<PluginState, { tone: Tone; label: string }> = {
  disabled: { tone: 'off', label: 'Disabled' },
  starting: { tone: 'attention', label: 'Starting' },
  idle: { tone: 'ok', label: 'Ready' },
  running: { tone: 'ok', label: 'Running' },
  error: { tone: 'attention', label: 'Retrying' },
  faulted: { tone: 'bad', label: 'Stopped after faults' },
  unusable: { tone: 'bad', label: 'Cannot run' },
};

/** One line on what the plugin is doing for the user right now. */
export function doing(plugin: PluginViewDto, pinned: string[]): string {
  if (plugin.state === 'disabled') return 'Not asked for anything.';
  if (plugin.state === 'faulted' || plugin.state === 'unusable') return plugin.message ?? 'No reason was given.';
  if (plugin.state === 'error') return `${plugin.message ?? 'The last request failed.'} Trying again.`;
  if (plugin.state === 'starting') return 'Waiting for its first answer.';
  const served = plugin.symbols.length > 0 ? plugin.symbols : pinned.filter((s) => !plugin.rejected.some((r) => r.symbol === s));
  if (served.length > 0) return `Prices ${served.join(', ')}.`;
  return pinned.length > 0 ? 'It serves none of the tickers chosen for it.' : 'No ticker uses it yet.';
}

const size = (bytes: number) => (bytes >= 1 << 20 ? `${Math.round(bytes / (1 << 20))} MB` : `${Math.max(1, Math.round(bytes / 1024))} KB`);

/** The limits the app holds a plugin to, in words. */
export function limitLines(limits: PluginLimitsDto): [string, string][] {
  return [
    ['Memory', size(limits.memory_bytes)],
    ['Time per call', `${limits.call_timeout_ms / 1000} seconds`],
    ['Processor per call', `${(limits.fuel_per_call / 1_000_000).toLocaleString('en-US')} million steps`],
    ['Requests', `${limits.http_requests_per_call} per call, ${limits.http_requests_per_minute} per minute`],
    ['Response size', size(limits.response_bytes)],
    ['Results per call', limits.events_per_call.toLocaleString('en-US')],
  ];
}

/** A ticker as the app writes it; null when it cannot be one. */
export function asSymbol(text: string): string | null {
  const symbol = text.trim().toUpperCase();
  return /^[\p{L}\p{N}.\-_^=:/]{1,20}$/u.test(symbol) ? symbol : null;
}
