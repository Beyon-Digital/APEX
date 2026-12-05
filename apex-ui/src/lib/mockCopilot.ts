// The browser mock of the Copilot's approval rules for Python, matching the desktop backend
// (apex-tauri/src/commands/copilot_python.rs): code runs only with an approval of exactly that code
// and those arguments, good once, for ten minutes, and never in Ask mode.
//
// A message holding "RUNPY backtest <strategy>", "RUNPY cell <notebook>" or "RUNPY train <estimator>"
// acts as the model asking for that run.

import type { ApprovalCodeDto, CopilotReplyDto, PendingApprovalDto } from './types';

export const MOCK_APPROVAL_TTL_MS = 10 * 60 * 1000;
const MAX_REVIEW_CHARS = 400_000;
const KEY_MARK = '#python=';

export interface MockPythonSources {
  strategy: (path: string) => string | undefined;
  notebook: (path: string) => string | undefined;
  estimator: (name: string) => string | undefined;
}

interface Request { asked: number; approved?: number }

const requests = new Map<string, Request>();
const approved = new Set<string>();
/** Runs already done, by approval key: a replay of the turn does not run them again. */
const done = new Set<string>();
/** How many times each piece of code ran (read by specs). */
export const mockPythonRuns: string[] = [];

const live = (key: string) => {
  const request = requests.get(key);
  return !!request && Date.now() - (request.approved ?? request.asked) < MOCK_APPROVAL_TTL_MS;
};

export function mockApproveTools(keys: string[]): number {
  if (keys.some((key) => key.includes(KEY_MARK) && !live(key))) {
    throw new Error('That request to run Python has expired or is no longer open, so nothing was approved. Ask again to review the code.');
  }
  for (const key of keys) {
    const request = requests.get(key);
    if (request) request.approved = Date.now();
    approved.add(key);
  }
  return keys.length;
}

/** Not a cryptographic hash: it only has to change when the mock's code does. */
function fingerprint(text: string): string {
  let hash = 2166136261;
  for (let i = 0; i < text.length; i += 1) hash = Math.imul(hash ^ text.charCodeAt(i), 16777619);
  return (hash >>> 0).toString(16).padStart(8, '0');
}

/** Line ends as Python takes them, invisible and text-reordering characters spelled out. */
function readable(source: string): string {
  return source
    .replace(/\r\n?/g, '\n')
    .replace(/(?![\n\t])[\p{Cc}\p{Cf}\u2028\u2029]/gu, (c) => `⟨U+${c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, '0')}⟩`);
}

const KINDS = {
  backtest: { tool: 'run_backtest', arg: 'path', summary: 'Backtests by running this Python on your computer with your full file access.' },
  cell: { tool: 'run_notebook_cell', arg: 'path', summary: 'Runs this Python on your computer with your full file access.' },
  train: { tool: 'train_ml_model', arg: 'estimator_file', summary: 'Trains by running this Python on your computer with your full file access.' },
} as const;

/** The reply to a message that asks to run Python, or `undefined` for any other message. */
export function mockPythonReply(message: string, mode: string, turnId: string, sources: MockPythonSources): CopilotReplyDto | undefined {
  const asked = /RUNPY (backtest|cell|train) (\S+)/.exec(message);
  if (!asked) return undefined;
  const kind = asked[1] as keyof typeof KINDS;
  const target = asked[2];
  const { tool, arg, summary } = KINDS[kind];
  const detail = `${tool} ${target}`;
  const reply = (text: string, ok: boolean, pending: PendingApprovalDto[] = []): CopilotReplyDto => ({
    reply: text,
    model: 'mock',
    provider: 'mock',
    mode,
    tool_calls: [{ name: tool, detail: pending.length > 0 ? `${detail} — awaiting approval` : detail, ok }],
    pending_approvals: pending,
  });

  if (mode === 'ask') return reply('[mock] Ask mode is read-only, so this was not done.', false);

  const source = kind === 'backtest' ? sources.strategy(target) : kind === 'cell' ? sources.notebook(target) : sources.estimator(target);
  if (source === undefined) return reply(`[mock] cannot read ${target}`, false);
  if (source.length > MAX_REVIEW_CHARS) return reply(`[mock] ${target} is too long to show for approval. Run it yourself.`, false);

  const call = `${tool}:{"${arg}":${JSON.stringify(target)}}`;
  const key = `${call}${KEY_MARK}${fingerprint(source)}@@${turnId}`;
  if (done.has(key)) return reply('[mock] ran the approved code', true);

  if (approved.has(key) && live(key)) {
    // Used up before running: an approval is good for one execution.
    approved.delete(key);
    requests.delete(key);
    done.add(key);
    mockPythonRuns.push(source);
    return reply('[mock] ran the approved code', true);
  }

  // An approval of the same call over other code is void.
  let changed = false;
  for (const [other, request] of requests) {
    if (other !== key && other.startsWith(`${call}${KEY_MARK}`) && other.endsWith(`@@${turnId}`)) {
      changed ||= request.approved !== undefined;
      requests.delete(other);
      approved.delete(other);
    }
  }
  approved.delete(key);
  requests.set(key, { asked: Date.now() });

  const text = readable(source);
  const code: ApprovalCodeDto[] = [{ label: `${target} (${fingerprint(source)})`, text, lines: text.replace(/\n$/, '').split('\n').length }];
  const note = changed ? ' The code changed after you approved it, so nothing ran. Review it again.' : '';
  return reply('Paused — approve the pending tool call(s) to continue.', false, [
    { key, name: tool, detail: `${detail} - ${summary}${note}`, code, expires_in_secs: MOCK_APPROVAL_TTL_MS / 1000 },
  ]);
}
