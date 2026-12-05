import React, { useCallback, useEffect, useRef, useState } from 'react';
import { Plus } from 'lucide-react';
import { describeRule } from '../../lib/alerts';
import { formatTimestamp } from '../../lib/format';
import { getAlertRules, removeAlert } from '../../lib/tauri';
import type { AlertRuleDto } from '../../lib/types';
import { useAlertHistoryStore, type AlertsView } from '../../stores/alertHistoryStore';
import { useArtifactStore } from '../../stores/artifactStore';
import { ConfirmDialog } from '../app/ConfirmDialog';
import { DeletedObjects } from '../audit/DeletedObjects';
import { VersionHistory } from '../audit/VersionHistory';
import { Button } from '../ui/button';
import { buttonVariants } from '../ui/buttonVariants';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '../ui/tabs';
import { cn } from '../../lib/cn';
import { AlertForm } from './AlertForm';

const message = (err: unknown) => (err instanceof Error ? err.message : String(err));

/** The rules, read once and again whenever something else changes them. */
function useAlertRules() {
  const [rules, setRules] = useState<AlertRuleDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const refresh = useCallback(async () => {
    try {
      const next = await getAlertRules();
      if (!Array.isArray(next)) throw new Error('The app did not list alerts.');
      setRules(next);
      setError(null);
    } catch (err) {
      setError(message(err));
    }
  }, []);
  // The Copilot or a restore can change the rules: the activity counter moves, and the list is read quietly.
  const changes = useArtifactStore((s) => s.activityVersion);
  useEffect(() => { void refresh(); }, [refresh, changes]);
  return { rules, error, setError, refresh };
}

const Empty: React.FC<{ text: string; action: string; onAction: () => void }> = ({ text, action, onAction }) => (
  <div className="flex flex-col items-center gap-2 px-3 py-2 text-center">
    <p className="text-sm text-text-2">{text}</p>
    <Button size="compact" onClick={onAction}>{action}</Button>
  </div>
);

/** Alert rules, and what has fired. */
export const AlertsPanel: React.FC = () => {
  const view = useAlertHistoryStore((s) => s.view);
  const setView = useAlertHistoryStore((s) => s.setView);
  const entries = useAlertHistoryStore((s) => s.entries);
  const clear = useAlertHistoryStore((s) => s.clear);
  const { rules, error, setError, refresh } = useAlertRules();
  const [creating, setCreating] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [removing, setRemoving] = useState<string | null>(null);
  const createButton = useRef<HTMLButtonElement>(null);

  const remove = async (id: string) => {
    setRemoving(id);
    try {
      if (!(await removeAlert(id))) throw new Error('That alert no longer exists.');
      await refresh();
    } catch (err) {
      setError(message(err));
    } finally {
      setRemoving(null);
    }
  };
  const openForm = () => { createButton.current?.focus(); setCreating(true); };
  const known = new Set((rules ?? []).map((r) => r.id));

  return (
    <Tabs value={view} onValueChange={(next) => setView(next as AlertsView)} className="flex h-full min-h-0 flex-col" data-testid="alerts-panel">
      <div className="flex shrink-0 items-center gap-1 border-b border-border px-2 py-1">
        <h2 className="sr-only">Alerts</h2>
        <TabsList aria-label="Alerts" className="mr-auto flex min-w-0 gap-1">
          <TabsTrigger value="rules" data-testid="alerts-tab-rules">Rules</TabsTrigger>
          <TabsTrigger value="history" data-testid="alerts-tab-history">History{entries.length > 0 && <span className="tabular-nums"> ({entries.length})</span>}</TabsTrigger>
        </TabsList>
        <Button ref={createButton} variant="ghost" size="icon" aria-label="New alert" title="New alert" onClick={() => setCreating(true)} data-testid="create-alert-button">
          <Plus size={16} strokeWidth={1.5} aria-hidden="true" />
        </Button>
      </div>

      <TabsContent value="rules" className="min-h-0 flex-1 overflow-y-auto">
        {error && (
          <div role="alert" className="flex flex-wrap items-center gap-2 border-b border-border px-3 py-1 text-xs text-text">
            <span className="min-w-0 flex-1 break-words text-danger">Alerts: {error}</span>
            <Button size="compact" onClick={() => void refresh()}>Try again</Button>
          </div>
        )}
        {rules === null && !error && (
          <div className="flex flex-col gap-2 p-3" data-testid="alerts-loading" aria-label="Loading alerts" role="status">
            {[0, 1].map((i) => <span key={i} className="block h-4 rounded bg-surface-2" />)}
          </div>
        )}
        {rules?.length === 0 && !error && <Empty text="No alert rules yet." action="Create an alert" onAction={openForm} />}
        {rules && rules.length > 0 && (
          <ul className="divide-y divide-border">
            {rules.map((rule) => {
              const what = describeRule(rule.rule);
              return (
                <li key={rule.id} className="flex flex-wrap items-center gap-x-2 gap-y-1 px-3 py-1" data-testid="alert-item">
                  <span className="min-w-0 flex-1 basis-32 break-words text-xs tabular-nums text-text">{what}{!rule.enabled && <span className="text-text-3"> (off)</span>}</span>
                  <span className="flex shrink-0 gap-1">
                    <VersionHistory kind="alert" id={rule.id} buttonLabel="Versions" testId={`alert-history-${rule.id}`} onRestored={() => void refresh()} className={cn(buttonVariants({ variant: 'ghost', size: 'compact' }), 'h-6 px-2 text-xs')} />
                    <Button
                      variant="ghost"
                      size="compact"
                      className="h-6 px-2 text-xs text-danger hover:text-danger"
                      disabled={removing === rule.id}
                      onClick={() => void remove(rule.id)}
                      title="Deleting an alert stops it. Its history is kept and you can restore it from Show deleted."
                      data-testid={`alert-remove-${rule.id}`}
                    >
                      Delete
                    </Button>
                  </span>
                </li>
              );
            })}
          </ul>
        )}
        <div className="px-3 py-2"><DeletedObjects kind="alert" onRestored={() => void refresh()} /></div>
      </TabsContent>

      <TabsContent value="history" className="min-h-0 flex-1 overflow-y-auto">
        {entries.length === 0 ? <Empty text="No alert has fired yet." action="Create an alert" onAction={openForm} /> : (
          <>
            <ol className="divide-y divide-border">
              {entries.map((entry) => (
                <li key={entry.id} className="px-3 py-1 text-xs" data-testid="alert-fired">
                  <p className="break-words tabular-nums text-text">{entry.message}</p>
                  <p className="text-text-3">
                    Received {formatTimestamp(entry.at)}
                    {rules && !error && !known.has(entry.ruleId) && '. The rule has since been deleted'}
                  </p>
                </li>
              ))}
            </ol>
            <div className="flex flex-wrap items-center gap-2 border-t border-border px-3 py-2">
              <p className="min-w-0 flex-1 basis-32 text-xs text-text-3">Kept on this computer, from what fired while APEX was open.</p>
              <Button size="compact" variant="destructive" onClick={() => setClearing(true)} data-testid="alerts-clear-history">Clear history</Button>
            </div>
          </>
        )}
      </TabsContent>

      {creating && <AlertForm onClose={() => setCreating(false)} onCreated={() => { setView('rules'); void refresh(); }} />}
      <ConfirmDialog
        open={clearing}
        onOpenChange={setClearing}
        title="Clear the alert history?"
        description={<p>This removes the {entries.length} fired alert{entries.length === 1 ? '' : 's'} kept on this computer. It cannot be undone. Your rules stay.</p>}
        confirmLabel="Clear history"
        dangerous
        onConfirm={() => { clear(); setClearing(false); }}
      />
    </Tabs>
  );
};
