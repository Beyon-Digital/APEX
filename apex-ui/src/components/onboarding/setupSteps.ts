// What each first-run step says, from what the app reports.
import type { BrokerConnectionDto, VaultStatus } from '../../lib/types';

export type StepState = 'done' | 'todo' | 'unknown' | 'checking';

export interface Step {
  state: StepState;
  detail: string;
}

interface Read<T> {
  data: T | null;
  error: string | null;
}

/** Nothing is claimed about a thing that could not be read, even when an earlier read worked. */
function unread<T>(read: Read<T>, what: string): Step | null {
  if (read.error) return { state: 'unknown', detail: `Could not read ${what}: ${read.error}` };
  if (read.data === null) return { state: 'checking', detail: `Reading ${what}.` };
  return null;
}

export function vaultStep(read: Read<VaultStatus>): Step {
  return unread(read, 'the vault') ?? (
    read.data === 'uninitialized' ? { state: 'todo', detail: 'No vault yet. Needed to save keys; paper trading works without it.' }
      : read.data === 'locked' ? { state: 'done', detail: 'Created and locked: saved keys are not in use.' }
        : { state: 'done', detail: 'Created and unlocked.' });
}

const named = (names: string[]) => (names.length < 2 ? names.join('') : `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`);

export function brokerStep(read: Read<BrokerConnectionDto[]>, activeId: string, paperChosen: boolean): Step {
  const waiting = unread(read, 'broker connections');
  if (waiting) return waiting;
  const connections = read.data!;
  const active = connections.find((c) => c.broker_id === activeId);
  const onPaper = !active || active.mode === 'paper';
  const target = onPaper ? 'Orders go to Paper Trading, simulated.' : `Orders go to ${active.display_name}, a live broker${active.authenticated ? '' : ' with no session'}.`;
  const connected = connections.filter((c) => c.mode === 'live' && c.authenticated);
  if (connected.length > 0) {
    const blocked = connected.filter((c) => c.live_blocked_reason).map((c) => c.display_name);
    return {
      state: 'done',
      detail: `${named(connected.map((c) => c.display_name))} ${connected.length === 1 ? 'is' : 'are'} connected. ${blocked.length ? `Live orders are blocked for ${named(blocked)}. ` : ''}${target}`,
    };
  }
  if (onPaper && paperChosen) return { state: 'done', detail: `Staying on paper. ${target}` };
  return { state: 'todo', detail: target };
}

export function symbolStep(symbols: string[], starter: readonly string[]): Step {
  if (symbols.length === 0) return { state: 'todo', detail: 'Your watchlists are empty.' };
  const sample = symbols.length === starter.length && starter.every((s) => symbols.includes(s));
  return { state: 'done', detail: `${symbols.length} symbol${symbols.length === 1 ? '' : 's'} on your watchlists${sample ? ' (the starter set)' : ''}.` };
}

export function tradeStep(opened: boolean): Step {
  return opened
    ? { state: 'done', detail: 'You have opened Trade.' }
    : { state: 'todo', detail: 'Chart, order ticket and positions. Sends nothing.' };
}
