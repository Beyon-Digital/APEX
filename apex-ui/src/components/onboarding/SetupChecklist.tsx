import React, { useEffect, useRef, useState } from 'react';
import { X } from 'lucide-react';
import { usePolled } from '../../hooks/usePolled';
import { cn } from '../../lib/cn';
import { listBrokerConnections, vaultStatus } from '../../lib/tauri';
import type { VaultStatus } from '../../lib/types';
import { useBrokerStore } from '../../stores/brokerStore';
import { STARTER_SYMBOLS, useMarketStore } from '../../stores/marketStore';
import { useSetupStore } from '../../stores/setupStore';
import { useUiStore } from '../../stores/uiStore';
import { useVaultStore } from '../../stores/vaultStore';
import { useWorkspaceStore } from '../../stores/workspaceStore';
import { StatusLabel, type Tone } from '../app/StatusLabel';
import { Button } from '../ui/button';
import { brokerStep, symbolStep, tradeStep, vaultStep, type Step, type StepState } from './setupSteps';

const POLL_MS = 3000;
/** Below this window height the open checklist leaves the order ticket too little. */
const SHORT_PX = 800;
const WORDS: Record<StepState, { word: string; tone: Tone }> = {
  done: { word: 'Done', tone: 'ok' },
  todo: { word: 'To do', tone: 'off' },
  unknown: { word: 'Not known', tone: 'attention' },
  checking: { word: 'Checking', tone: 'off' },
};

async function readVault(): Promise<VaultStatus> {
  const result = await vaultStatus();
  if (!['uninitialized', 'locked', 'unlocked'].includes(result?.status)) throw new Error('The app did not report the vault status.');
  return result.status;
}

async function readConnections() {
  const connections = await listBrokerConnections();
  if (!Array.isArray(connections)) throw new Error('The app did not list brokers.');
  return connections;
}

const Item: React.FC<{ id: string; title: string; step: Step; children?: React.ReactNode }> = ({ id, title, step, children }) => (
  <li className="flex min-w-0 flex-col items-start gap-1 border-t border-border py-2" data-testid={`setup-step-${id}`} data-state={step.state}>
    <div className="flex w-full flex-wrap items-center justify-between gap-x-2">
      <h3 className="text-sm font-medium">{title}</h3>
      <span className="text-xs"><StatusLabel tone={WORDS[step.state].tone}>{WORDS[step.state].word}</StatusLabel></span>
    </div>
    <p className="break-words text-xs text-text-2">{step.detail}</p>
    {children && <div className="mt-auto flex flex-wrap gap-2 pt-1">{children}</div>}
  </li>
);

const Checklist: React.FC = () => {
  const { collapsed, paperChosen, tradeOpened, asked, answered, dismiss, setCollapsed, choosePaper } = useSetupStore();
  // Open where there is room; in a short window it starts as one line, so that the work keeps its height.
  const [short] = useState(() => window.innerHeight < SHORT_PX);
  const folded = collapsed ?? short;
  const vault = usePolled(readVault, POLL_MS);
  const connections = usePolled(readConnections, POLL_MS);
  const activeBrokerId = useBrokerStore((s) => s.activeBrokerId);
  const symbols = useMarketStore((s) => s.watchlist);
  // The vault dialog changes this: read the vault again at once.
  const gate = useVaultStore((s) => s.status);
  const { refresh: readVaultNow } = vault;
  useEffect(() => { void readVaultNow(); }, [gate, readVaultNow]);

  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    if (!asked) return;
    heading.current?.focus();
    answered();
  }, [asked, answered]);

  // Once the vault is made from here, the button that opened the dialog is gone: focus comes back to the list.
  const openedVault = useRef(false);
  useEffect(() => {
    if (gate !== 'unlocked' || !openedVault.current) return;
    openedVault.current = false;
    const timer = window.setTimeout(() => { if (document.activeElement === document.body) heading.current?.focus(); }, 50);
    return () => window.clearTimeout(timer);
  }, [gate]);

  const active = connections.data?.find((c) => c.broker_id === activeBrokerId);
  const onLive = active !== undefined && active.mode !== 'paper';

  const openVault = () => {
    if (!vault.data) return;
    openedVault.current = true;
    // Opens the vault dialog on what the app has just reported.
    useVaultStore.setState({ status: vault.data, dismissed: false });
  };
  const stayOnPaper = () => {
    useBrokerStore.getState().setActiveBrokerId('paper');
    choosePaper();
    heading.current?.focus();
  };
  // Showing a panel is all these do: nothing is armed, switched on or sent.
  const openTrade = () => {
    // In a short window the open list would leave the order ticket too little.
    if (short) setCollapsed(true);
    useWorkspaceStore.getState().setCommandTab('chart');
  };
  const addSymbols = () => {
    const workspace = useWorkspaceStore.getState();
    openTrade();
    if (workspace.viewMode === 'tiles') workspace.ensureTile('watchlist');
    useUiStore.getState().askToAddSymbol();
  };
  const close = () => {
    dismiss();
    // Where it can be brought back from.
    document.querySelector<HTMLElement>('[data-testid="open-settings"]')?.focus();
  };

  const vaultNow = vaultStep(vault);
  const brokerNow = brokerStep(connections, activeBrokerId, paperChosen);
  const symbolsNow = symbolStep(symbols, STARTER_SYMBOLS);
  const tradeNow = tradeStep(tradeOpened);
  const steps: { id: string; title: string; step: Step; actions: React.ReactNode }[] = [
    {
      id: 'vault', title: 'Create a vault', step: vaultNow,
      actions: vaultNow.state === 'unknown' ? <Button size="compact" onClick={() => void vault.refresh()} data-testid="setup-vault-retry">Try again</Button>
        : vault.data === 'uninitialized' ? <Button size="compact" onClick={openVault} data-testid="setup-vault-action">Create vault</Button>
          : vault.data === 'locked' ? <Button size="compact" onClick={openVault} data-testid="setup-vault-action">Unlock vault</Button>
            : null,
    },
    {
      id: 'broker', title: 'Paper or a broker', step: brokerNow,
      actions: (
        <>
          {brokerNow.state === 'unknown' && <Button size="compact" onClick={() => void connections.refresh()} data-testid="setup-broker-retry">Try again</Button>}
          {(onLive || !paperChosen) && <Button size="compact" onClick={stayOnPaper} data-testid="setup-broker-paper">{onLive ? 'Switch to paper' : 'Stay on paper'}</Button>}
          <Button size="compact" variant="ghost" onClick={() => useUiStore.getState().openConnections('orders')} data-testid="setup-broker-connect">Connect broker</Button>
        </>
      ),
    },
    {
      id: 'symbols', title: 'Add symbols', step: symbolsNow,
      actions: <Button size="compact" variant={symbolsNow.state === 'done' ? 'ghost' : 'secondary'} onClick={addSymbols} data-testid="setup-symbols-action">Add a symbol</Button>,
    },
    {
      id: 'trade', title: 'Open Trade', step: tradeNow,
      actions: <Button size="compact" variant={tradeNow.state === 'done' ? 'ghost' : 'secondary'} onClick={openTrade} data-testid="setup-trade-action">Open Trade</Button>,
    },
  ];
  const done = steps.filter((s) => s.step.state === 'done').length;
  const next = steps.find((s) => s.step.state !== 'done');

  return (
    <section aria-labelledby="setup-title" className="shrink-0 border-b border-border bg-surface text-text" data-testid="setup-checklist">
      <div className="flex flex-wrap items-center gap-2 px-3 py-2">
        <h2 id="setup-title" ref={heading} tabIndex={-1} className="text-sm font-semibold">Set up APEX</h2>
        <span className="text-xs tabular-nums text-text-2" data-testid="setup-progress">{done === steps.length ? `All ${steps.length} done` : `${done} of ${steps.length} done`}</span>
        <div className="mr-auto flex min-w-0 flex-1 flex-wrap items-center gap-2 pl-2">
          {folded && next && (
            <>
              <span className="text-xs text-text-2" data-testid="setup-next">Next: {next.title}{next.step.state === 'unknown' ? ' (not known)' : ''}</span>
              {next.actions}
            </>
          )}
        </div>
        <Button size="compact" variant="ghost" aria-expanded={!folded} aria-controls="setup-steps" onClick={() => setCollapsed(!folded)} data-testid="setup-collapse">
          {folded ? 'Show steps' : 'Hide steps'}
        </Button>
        <Button size="icon" variant="ghost" aria-label="Dismiss the setup checklist" title="Dismiss. Reopen it from Settings, General." onClick={close} data-testid="setup-dismiss">
          <X size={16} strokeWidth={1.5} aria-hidden="true" />
        </Button>
      </div>
      {/* Never taller than a few lines: where text runs long it scrolls rather than push the work away. */}
      <ol id="setup-steps" className={cn('max-h-48 grid-cols-2 gap-x-4 overflow-y-auto px-3 lg:grid-cols-4', folded ? 'hidden' : 'grid')}>
        {!folded && steps.map((s) => <Item key={s.id} id={s.id} title={s.title} step={s.step}>{s.actions}</Item>)}
      </ol>
    </section>
  );
};

/**
 * The first-run checklist, a strip above the workspace. It never covers anything: dismiss it, fold
 * it, or ignore it. It appears by itself only where no vault has been created yet.
 */
export const SetupChecklist: React.FC = () => {
  const visibility = useSetupStore((s) => s.visibility);
  const offer = useSetupStore((s) => s.offer);
  useEffect(() => {
    if (useSetupStore.getState().visibility !== 'unseen') return;
    // A vault that cannot be read says nothing about a first run: nothing is shown.
    void readVault().then((status) => { if (status === 'uninitialized') offer(); }).catch(() => undefined);
  }, [offer]);
  return visibility === 'open' ? <Checklist /> : null;
};
