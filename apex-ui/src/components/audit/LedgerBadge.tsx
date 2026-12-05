import React, { useEffect, useRef, useState } from 'react';
import { Copy } from 'lucide-react';
import { formatTimestamp, timeZoneLabel } from '../../lib/format';
import { exactTime, relativeTime } from '../ml/modelUtils';
import { StatusLabel, type Tone } from '../app/StatusLabel';
import { ErrorNotice, Skeleton } from '../app/states';
import { Button } from '../ui/button';
import { useLedgerStatus } from './useLedger';

type BadgeState = 'ok' | 'problem' | 'unverified';
const TONE: Record<BadgeState, Tone> = { ok: 'ok', problem: 'bad', unverified: 'off' };

const clock = (iso: string | null): string => {
  if (!iso) return '';
  const at = new Date(iso);
  return Number.isNaN(at.getTime()) ? '' : `${at.toLocaleTimeString()} ${timeZoneLabel(at)}`;
};

const badgeState = (ok: boolean | null | undefined): BadgeState => (ok === true ? 'ok' : ok === false ? 'problem' : 'unverified');

/** The ledger's integrity at a glance. `onOpen` jumps to the full view; `compact` leaves the button to it. */
export const LedgerBadge: React.FC<{ onOpen?: () => void; compact?: boolean }> = ({ onOpen, compact }) => {
  const { status, verifying, verify, statusError, verifyError } = useLedgerStatus();
  // A verdict is only repeated while the status it came with can still be read.
  const state = statusError ? 'unverified' : badgeState(status?.ok);
  const text = statusError ? 'Integrity not known' : !status ? 'Reading integrity'
    : state === 'ok' ? `Verified OK ${clock(status.last_verified_at)}`.trim() : state === 'problem' ? 'Integrity problem' : 'Not verified';
  return (
    <span className="flex min-w-0 flex-wrap items-center gap-2" data-testid="ledger-badge" data-state={state}>
      <Button
        variant="ghost" size="compact" onClick={onOpen} data-testid="ledger-badge-text"
        title={statusError ?? (status?.last_verified_at ? `Last verified ${exactTime(status.last_verified_at)}` : 'The audit ledger has not been verified since the app started.')}
        className="px-2 text-xs"
      >
        <StatusLabel tone={TONE[state]}>{text}</StatusLabel>
      </Button>
      {!compact && <Button size="compact" disabled={verifying} onClick={() => void verify()} data-testid="ledger-badge-verify">{verifying ? 'Verifying…' : 'Verify now'}</Button>}
      {!compact && verifyError && <span role="alert" className="min-w-0 break-words text-xs text-danger" data-testid="ledger-badge-error">The check could not run: {verifyError}</span>}
    </span>
  );
};

const HeadRow: React.FC<{ name: string; label: string; hash: string | null | undefined; onCopied: (msg: string) => void }> = ({ name, label, hash, onCopied }) => {
  const copy = async () => {
    if (!hash) return;
    try { await navigator.clipboard.writeText(hash); onCopied(`Copied the ${label.toLowerCase()} head hash.`); } catch { onCopied('Could not copy: the clipboard is not available.'); }
  };
  return (
    <li className="flex items-center gap-2 border-b border-border py-2" data-testid={`ledger-head-row-${name}`}>
      <div className="min-w-0 flex-1">
        <p className="text-sm">{label}</p>
        {hash
          ? <p className="break-all font-mono text-xs text-text-2" data-testid={`ledger-head-${name}`}>{hash}</p>
          : <p className="text-xs text-text-3" data-testid={`ledger-head-${name}`}>Nothing recorded yet</p>}
      </div>
      <Button variant="ghost" size="icon" disabled={!hash} aria-label={`Copy the ${label.toLowerCase()} head hash`} title="Copy" onClick={() => void copy()} data-testid={`ledger-copy-${name}`}>
        <Copy size={16} strokeWidth={1.5} aria-hidden="true" />
      </Button>
    </li>
  );
};

const count = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`;

/** Integrity view: run the check, see what it found, copy the head hashes. */
export const IntegrityView: React.FC = () => {
  const { status, result, verifying, verify, refresh, statusError, verifyError } = useLedgerStatus();
  const [notice, setNotice] = useState<string | null>(null);
  const timer = useRef<number>();
  useEffect(() => () => window.clearTimeout(timer.current), []);
  const flash = (message: string) => {
    window.clearTimeout(timer.current);
    setNotice(message);
    timer.current = window.setTimeout(() => setNotice(null), 4000);
  };
  const state = badgeState(status?.ok);
  const when = status?.last_verified_at ? formatTimestamp(status.last_verified_at) : '';
  return (
    <div className="min-h-0 flex-1 overflow-y-auto" role="region" aria-label="Audit integrity" tabIndex={0} data-testid="ledger-integrity">
      {statusError && (
        <ErrorNotice onRetry={() => void refresh()} testId="ledger-status-error" retryTestId="ledger-status-retry">
          {status ? `This status may be out of date: ${statusError}` : `Could not read the ledger status: ${statusError}`}
        </ErrorNotice>
      )}
      <div className="flex max-w-reading flex-col gap-8 p-4">
        <section aria-labelledby="integrity-title">
          <h3 id="integrity-title" className="text-sm font-semibold">Integrity check</h3>
          {!status && !statusError && <Skeleton label="Reading the ledger status" lines={2} testId="ledger-status-loading" className="px-0" />}
          {status && (
            <div className="mt-2 text-sm">
              <p data-testid="ledger-state">
                <StatusLabel tone={TONE[state]}>
                  {state === 'ok' ? `The last check, ${when}, found no problems.` : state === 'problem' ? `The last check, ${when}, found problems.` : 'Not verified since APEX started.'}
                </StatusLabel>
              </p>
              <p className="mt-1 text-text-2" data-testid="ledger-counts">{count(status.records, 'version')} of {count(status.objects, 'object')} recorded.</p>
              {state === 'problem' && !result && !verifying && <p className="mt-1 text-text-2">Verify again to list them.</p>}
            </div>
          )}
          <Button variant="primary" className="mt-3" disabled={verifying} onClick={() => void verify()} data-testid="ledger-verify">{verifying ? 'Verifying…' : 'Verify now'}</Button>
          {verifying && <p className="mt-2 text-sm text-text-2" role="status" data-testid="ledger-verify-progress">Checking every version, stored file and event in the logs…</p>}
          {verifyError && <p role="alert" className="mt-2 break-words text-sm text-danger" data-testid="ledger-verify-error">The check could not run: {verifyError}</p>}
          {result && !verifying && (
            <div className="mt-4 text-sm" data-testid="ledger-verify-result" data-ok={result.ok}>
              <p data-testid="ledger-verify-summary">
                <span className={result.ok ? 'font-medium' : 'font-semibold text-danger'}>{result.ok ? 'Everything checks out.' : `${count(result.problems.length, 'problem')} found.`}</span>
                <span className="text-text-2"> Checked {count(result.checked_records, 'version')}, {count(result.checked_blobs, 'stored file')} and {count(result.checked_events, 'event')}, {relativeTime(result.verified_at)}.</span>
              </p>
              {result.problems.length > 0 && (
                <ul className="mt-2 border-t border-border" data-testid="ledger-problems">
                  {result.problems.map((p, i) => (
                    <li key={`${p.kind}-${p.where}-${i}`} className="border-b border-border border-l-2 border-l-danger py-2 pl-3" data-testid="ledger-problem">
                      <p className="break-words">
                        <span className="font-mono text-xs text-danger" data-testid="ledger-problem-kind">{p.kind}</span>
                        <span className="ml-2 break-all font-mono text-xs" data-testid="ledger-problem-where">{p.where}</span>
                      </p>
                      <p className="break-words text-text-2" data-testid="ledger-problem-detail">{p.detail}</p>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          )}
        </section>

        {status && (
          <section aria-labelledby="heads-title">
            <h3 id="heads-title" className="text-sm font-semibold">Head hashes</h3>
            <ul className="mt-1">
              <HeadRow name="ledger" label="Versions (ledger)" hash={status.head_hash} onCopied={flash} />
              <HeadRow name="activity" label="Activity log" hash={status.stream_heads.activity} onCopied={flash} />
              <HeadRow name="orders" label="Order events" hash={status.stream_heads.orders} onCopied={flash} />
            </ul>
            {notice && <p className="mt-2 text-xs text-text-2" role="status" data-testid="ledger-copy-notice">{notice}</p>}
            <p className="mt-3 text-xs text-text-3" data-testid="ledger-limit-note">
              Each record carries the hash of the one before it, so an edit or deletion in the middle of a log breaks the chain and shows up as a problem. Someone with full write access to the data folder could rewrite the whole log and recompute every hash. Copy these somewhere safe (a note, an email, another machine) to detect a later rewrite of the whole log: if the chain no longer contains a hash you saved, it was rewritten.
            </p>
          </section>
        )}
      </div>
    </div>
  );
};
