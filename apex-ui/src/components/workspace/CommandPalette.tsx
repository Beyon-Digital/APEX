import React, { useCallback, useEffect, useRef, useState } from 'react';
import * as Dialog from '@radix-ui/react-dialog';
import { Command } from 'cmdk';
import { Search } from 'lucide-react';
import { useUiStore } from '../../stores/uiStore';
import { useArmStore } from '../../stores/armStore';
import { useLiveStore } from '../../stores/liveStore';
import { useMarketStore } from '../../stores/marketStore';
import { useSetupStore } from '../../stores/setupStore';
import { useWorkspaceStore } from '../../stores/workspaceStore';
import { disarmLive, stopEverything } from '../../lib/liveActions';
import { matchSymbol } from '../../lib/resolveSymbol';
import { useSymbolSearch } from '../common/useSymbolOptions';
import { ConfirmDialog } from '../app/ConfirmDialog';
import { AREAS } from './areas';
import { MULTI_PANELS, PANEL_DEFS } from './panels';
import { SETTINGS_TABS } from './settingsSections';

interface Entry {
  id: string;
  label: string;
  /** Extra words that find this entry. */
  keywords?: string;
  /** Shown on the right: a shortcut or what the entry is. */
  hint?: string;
  run: () => void;
}

interface Group {
  heading: string;
  entries: Entry[];
}

/** Panels that can be tiled but have no sidebar section of their own. */
const SIDE_PANELS = PANEL_DEFS.filter(
  (panel) => panel.id !== 'copilot' && !AREAS.some((area) => area.tabs.some((tab) => tab.id === panel.id)),
);

/** Every word typed must appear somewhere in the entry or its group. */
function matching(groups: Group[], query: string): Group[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  return groups
    .map((group) => ({
      ...group,
      entries: group.entries.filter((entry) => {
        const text = `${group.heading} ${entry.label} ${entry.keywords ?? ''}`.toLowerCase();
        return words.every((word) => text.includes(word));
      }),
    }))
    .filter((group) => group.entries.length > 0);
}

/**
 * Ctrl/Cmd+K: one searchable list of sections, panels, actions, settings and symbols.
 * Text that matches nothing does nothing.
 */
export const CommandPalette: React.FC = () => {
  const open = useUiStore((s) => s.paletteOpen);
  const openPalette = useUiStore((s) => s.openPalette);
  const closePalette = useUiStore((s) => s.closePalette);
  const [query, setQuery] = useState('');
  const [wasOpen, setWasOpen] = useState(open);
  // Cleared as it opens, before anything is drawn: cleared any later, the field comes back holding
  // the last search, and what is typed in that moment is wiped, leaving Enter on the first entry.
  if (open !== wasOpen) {
    setWasOpen(open);
    if (open) setQuery('');
  }
  const [confirmingStop, setConfirmingStop] = useState(false);
  const returnTo = useRef<HTMLElement | null>(null);
  /** The chosen entry, run once the palette has closed and given focus back. */
  const chosen = useRef<(() => void) | null>(null);

  const armed = useLiveStore((s) => s.status.armed);
  const viewMode = useWorkspaceStore((s) => s.viewMode);
  const copilotShown = useWorkspaceStore((s) =>
    s.viewMode === 'focus' ? s.copilotSideOpen : s.tiles.some((t) => t.i === 'copilot'));
  const sidebarCollapsed = useUiStore((s) => s.sidebarCollapsed);
  const watchlist = useMarketStore((s) => s.watchlist);
  const symbols = useSymbolSearch(open ? query : '', watchlist, 8);

  const setOpen = useCallback((next: boolean) => (next ? openPalette() : closePalette()), [openPalette, closePalette]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.shiftKey || event.altKey || event.key.toLowerCase() !== 'k') return;
      // The code editor uses Ctrl+K to start its own key chords.
      if (event.target instanceof Element && event.target.closest('.monaco-editor')) return;
      event.preventDefault();
      setOpen(!open);
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [open, setOpen]);

  const workspace = () => useWorkspaceStore.getState();
  const ui = () => useUiStore.getState();

  const places: Group[] = AREAS.map((area) => ({
    heading: area.label,
    entries: area.tabs.map((tab) => ({ id: `tab-${tab.id}`, label: tab.label, run: () => workspace().setCommandTab(tab.id) })),
  }));

  const selectedSymbol = () => workspace().selectedSymbol ?? useMarketStore.getState().watchlist[0] ?? 'RELIANCE.NS';

  const panels: Group = {
    heading: 'Panels',
    entries: viewMode === 'tiles'
      ? [...SIDE_PANELS.map((panel) => ({
        id: `panel-${panel.id}`,
        label: `Show ${panel.title.toLowerCase()}`,
        keywords: 'tile add',
        run: () => {
          ui().closePage();
          workspace().ensureTile(panel.id);
        },
      })), ...PANEL_DEFS.filter((panel) => MULTI_PANELS.includes(panel.id)).map((panel) => ({
        id: `another-${panel.id}`,
        label: `Add another ${panel.title.toLowerCase()}`,
        keywords: 'tile second compare',
        run: () => {
          ui().closePage();
          workspace().addInstance(panel.id, selectedSymbol());
        },
      }))]
      : [],
  };

  const actions: Group = {
    heading: 'Actions',
    entries: [
      armed
        ? { id: 'disarm', label: 'Disarm live trading', keywords: 'off safe', run: () => void disarmLive() }
        : { id: 'arm', label: 'Arm live trading', keywords: 'on enable real', run: () => useArmStore.getState().ask() },
      { id: 'stop', label: 'Stop everything (kill switch)', keywords: 'halt cancel panic', hint: 'Ctrl+Shift+K', run: () => setConfirmingStop(true) },
      { id: 'copilot', label: copilotShown ? 'Hide Copilot' : 'Show Copilot', keywords: 'ai chat assistant', hint: 'Ctrl+Shift+A', run: () => workspace().toggleCopilot() },
      { id: 'view', label: viewMode === 'tiles' ? 'Switch to focus view' : 'Switch to tiled view', keywords: 'layout single panel grid', run: () => workspace().setViewMode(viewMode === 'tiles' ? 'focus' : 'tiles') },
      { id: 'sidebar', label: sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar', keywords: 'hide show navigation', hint: 'Ctrl+B', run: () => ui().setSidebarCollapsed(!sidebarCollapsed) },
      { id: 'save-layout', label: 'Save layout', keywords: 'workspace', run: () => ui().openDialog('save-layout') },
      { id: 'load-layout', label: 'Load layout', keywords: 'workspace open', run: () => ui().openDialog('load-layout') },
      { id: 'setup', label: 'Show setup checklist', keywords: 'first run onboarding getting started vault', run: () => useSetupStore.getState().show() },
    ],
  };

  const connections: Group = {
    heading: 'Connections',
    entries: [
      { id: 'connections-data', label: 'Connections: live data', keywords: 'live data source feed adapter quote symbol market', hint: 'Sources', run: () => ui().openConnections('data') },
      { id: 'connections-plugins', label: 'Connections: data plugins', keywords: 'install plugin apexplug signed custom adapter data source', hint: 'Sources', run: () => ui().openConnections('data', 'plugins') },
      { id: 'connections-orders', label: 'Connections: orders and Zerodha login', keywords: 'broker account order execution zerodha login daily token credentials vault adapter', hint: 'Accounts', run: () => ui().openConnections('orders') },
    ],
  };

  const settings: Group = {
    heading: 'Settings',
    entries: SETTINGS_TABS.map((tab) => ({
      id: `settings-${tab.id}`,
      label: `Settings: ${tab.label}`,
      keywords: tab.hint,
      hint: tab.hint,
      run: () => ui().openSettings(tab.id),
    })),
  };

  const found: Group = {
    heading: 'Symbols',
    entries: symbols.options.map((option) => ({
      id: `symbol-${option.symbol}`,
      label: option.symbol,
      hint: [option.name, option.exchange].filter(Boolean).join(' · '),
      run: () => {
        workspace().setCommandSymbol(option.symbol);
        workspace().setCommandTab('chart');
      },
    })),
  };

  const fixed = matching([...places, panels, actions, connections, settings], query);
  // A ticker typed exactly comes before anything that merely contains those letters.
  const exact = matchSymbol(query, symbols.options.map((option) => option.symbol));
  const groups = found.entries.length === 0 ? fixed : exact ? [found, ...fixed] : [...fixed, found];

  const choose = (entry: Entry) => {
    chosen.current = entry.run;
    setOpen(false);
  };

  return (
    <>
      <Dialog.Root open={open} onOpenChange={setOpen}>
        <Dialog.Portal>
          <Dialog.Overlay className="fixed inset-0 z-overlay bg-scrim/40" />
          <Dialog.Content
            data-testid="command-palette"
            aria-describedby={undefined}
            onOpenAutoFocus={() => {
              // Read before focus moves in: wherever it was opened from, that is where it returns.
              returnTo.current = document.activeElement as HTMLElement | null;
            }}
            onCloseAutoFocus={(event) => {
              event.preventDefault();
              returnTo.current?.focus();
              chosen.current?.();
              chosen.current = null;
            }}
            className="fixed left-1/2 top-palette z-overlay w-[min(40rem,calc(100vw-2rem))] -translate-x-1/2 overflow-hidden rounded-lg border border-border bg-surface shadow-overlay"
          >
            <Dialog.Title className="sr-only">Command palette</Dialog.Title>
            <Command label="Command palette" shouldFilter={false} loop>
              {/* The padding leaves room for the focus ring around the field. */}
              <div className="border-b border-border p-2">
                <div className="relative">
                  <Search size={16} strokeWidth={1.5} aria-hidden="true" className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-text-3" />
                  <Command.Input
                    value={query}
                    onValueChange={setQuery}
                    placeholder="Search actions and symbols"
                    data-testid="palette-input"
                    className="h-10 w-full min-w-0 rounded border border-border-strong bg-surface pl-9 pr-3 text-base text-text placeholder:text-text-3"
                  />
                </div>
              </div>
              <Command.List className="max-h-[min(24rem,60vh)] overflow-y-auto p-2">
                <Command.Empty className="px-2 py-6 text-center text-sm text-text-2">
                  {symbols.searching ? 'Searching symbols…' : 'No matches'}
                </Command.Empty>
                {groups.map((group) => (
                  <Command.Group
                    key={group.heading}
                    heading={group.heading}
                    className="[&_[cmdk-group-heading]]:px-2 [&_[cmdk-group-heading]]:py-1 [&_[cmdk-group-heading]]:text-xs [&_[cmdk-group-heading]]:font-medium [&_[cmdk-group-heading]]:text-text-3"
                  >
                    {group.entries.map((entry) => (
                      <Command.Item
                        key={entry.id}
                        value={entry.id}
                        onSelect={() => choose(entry)}
                        className="flex h-9 cursor-pointer items-center justify-between gap-3 rounded px-2 text-sm text-text data-[selected=true]:bg-surface-2"
                      >
                        <span className="truncate">{entry.label}</span>
                        {entry.hint && <span className="truncate text-xs text-text-3">{entry.hint}</span>}
                      </Command.Item>
                    ))}
                  </Command.Group>
                ))}
              </Command.List>
            </Command>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>
      <ConfirmDialog
        open={confirmingStop}
        onOpenChange={setConfirmingStop}
        title="Stop everything?"
        description="Halts trading and will cancel all working live orders. Positions are left open."
        confirmLabel="Stop everything"
        dangerous
        onConfirm={() => {
          setConfirmingStop(false);
          void stopEverything();
        }}
      />
    </>
  );
};
