import React, { useEffect, useState } from 'react';
import { formatTimestamp } from '../../lib/format';
import { ledgerVersion, restoreStrategyVersion } from '../../lib/tauri';
import type { VersionDto } from '../../lib/types';
import { useStrategyStore } from '../../stores/strategyStore';
import { ConfirmDialog } from '../app/ConfirmDialog';
import { ACTOR_LABELS } from '../audit/auditUtils';
import { Button } from '../ui/button';
import { RecordProblem } from './Recorded';
import type { RecordState } from './useStrategyData';

const message = (err: unknown) => (err instanceof Error ? err.message : String(err));
const keyOf = (v: VersionDto) => `${v.object_id}@${v.version}`;

const Content: React.FC<{ version: VersionDto }> = ({ version }) => {
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let stale = false;
    ledgerVersion('strategy', version.object_id, version.version)
      .then((content) => { if (!stale) setText(content.text ?? 'This version has no text to show.'); })
      .catch((err) => { if (!stale) setError(message(err)); });
    return () => { stale = true; };
  }, [version.object_id, version.version]);
  if (error) return <p role="alert" className="mt-2 break-words text-sm text-danger">Could not read this version: {error}</p>;
  if (text === null) return <span aria-label="Reading the version" className="mt-2 block h-4 rounded bg-surface-2" />;
  return <pre className="mt-2 max-h-64 overflow-auto rounded border border-border p-3 font-mono text-xs" tabIndex={0} aria-label={`Content of version ${version.version}`} data-testid="strategy-version-content">{text}</pre>;
};

/** Every version of a strategy, under every name it has had. */
export const VersionsTab: React.FC<{ path: string; state: RecordState; dirty: boolean }> = ({ path, state, dirty }) => {
  const [viewing, setViewing] = useState<string | null>(null);
  const [asked, setAsked] = useState<VersionDto | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const versions = state.record?.versions ?? [];
  const head = versions[0];

  const restore = async () => {
    if (!asked) return;
    setBusy(true);
    setError(null);
    try {
      await restoreStrategyVersion(path, asked.object_id, asked.version);
      setAsked(null);
      await useStrategyStore.getState().sync();
      state.reload();
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="flex flex-col gap-2" data-testid="strategy-versions">
      <h3 className="text-sm font-semibold">Versions</h3>
      <RecordProblem state={state} />
      {state.record && versions.length === 0 && <p className="text-sm text-text-2">No version of this strategy is recorded. Save it to make one.</p>}
      {versions.length > 0 && (
        <ol className="divide-y divide-border">
          {versions.map((version) => {
            const current = version === head;
            const deleted = version.action === 'delete';
            const open = viewing === keyOf(version);
            return (
              <li key={keyOf(version)} className="py-2" data-testid="strategy-version-row" data-name={version.object_id} data-version={version.version} data-action={version.action}>
                <div className="flex flex-wrap items-center gap-3">
                  <div className="min-w-0 flex-1">
                    <p className="text-sm">
                      <span className="font-medium tabular-nums">Version {version.version}</span>
                      {version.object_id !== path && <span className="text-text-2"> as {version.object_id}</span>}
                      {current && <span className="text-text-2">, current</span>}
                    </p>
                    <p className="break-words text-xs text-text-2">{version.summary}</p>
                    <p className="text-xs tabular-nums text-text-3">{formatTimestamp(version.ts)} by {ACTOR_LABELS[version.actor] ?? version.actor}</p>
                  </div>
                  {!deleted && (
                    <div className="flex gap-2">
                      <Button size="compact" variant="ghost" aria-expanded={open} onClick={() => setViewing(open ? null : keyOf(version))} data-testid="strategy-version-view">{open ? 'Hide' : 'View'}</Button>
                      <Button size="compact" disabled={current || !version.retained} title={current ? 'This is the current version' : undefined} onClick={() => { setError(null); setAsked(version); }} data-testid="strategy-version-restore">Restore</Button>
                    </div>
                  )}
                </div>
                {open && <Content version={version} />}
              </li>
            );
          })}
        </ol>
      )}
      <p className="max-w-reading text-xs text-text-3">Nothing here is ever overwritten: a restore adds a version.</p>
      {asked && (
        <ConfirmDialog
          open
          onOpenChange={(open) => { if (!open) setAsked(null); }}
          title={`Restore version ${asked.version}?`}
          description={
            <>
              <p>The content of version {asked.version} of {asked.object_id} is saved as a new version of {path}. Every earlier version stays.</p>
              {dirty && <p className="mt-2">Your unsaved edits stay in the editor; the Code tab then asks whether to load the restored version.</p>}
            </>
          }
          confirmLabel="Restore"
          onConfirm={() => void restore()}
          busy={busy}
          error={error}
          testIds={{ content: 'strategy-restore-dialog', confirm: 'strategy-restore-confirm' }}
        />
      )}
    </section>
  );
};
