import React, { useCallback, useEffect, useState } from 'react';
import {
  FolderOpen, LayoutGrid, MessageSquare, PanelLeftClose, PanelLeftOpen, Save, Settings, Square, type LucideIcon,
} from 'lucide-react';
import { AREAS } from './areas';
import type { CenterTab } from './workspaceTabs';

const COLLAPSED_KEY = 'apex.sidebar.collapsed';
/** Below this width the sidebar starts collapsed, to leave the panels room. */
const ROOMY_PX = 1280;

function initiallyCollapsed(): boolean {
  try {
    const saved = localStorage.getItem(COLLAPSED_KEY);
    if (saved !== null) return saved === 'true';
  } catch {
    // storage unavailable: decide from the width
  }
  return window.innerWidth < ROOMY_PX;
}

interface SidebarProps {
  current: CenterTab;
  onSelect: (tab: CenterTab) => void;
  copilotShown: boolean;
  onToggleCopilot: () => void;
  tiled: boolean;
  onToggleView: () => void;
  onSaveLayout: () => void;
  onLoadLayout: () => void;
  onSettings: () => void;
  /** A short confirmation to show above the actions. */
  notice?: React.ReactNode;
}

const item = 'flex h-9 shrink-0 items-center gap-2 rounded px-2 text-sm text-text-2 hover:bg-surface-2 hover:text-text';

const Action: React.FC<{
  icon: LucideIcon;
  label: string;
  collapsed: boolean;
  onClick: () => void;
  testId: string;
  title?: string;
  pressed?: boolean;
}> = ({ icon: Icon, label, collapsed, onClick, testId, title, pressed }) => (
  <button
    type="button"
    onClick={onClick}
    data-testid={testId}
    aria-label={collapsed ? label : undefined}
    aria-pressed={pressed}
    title={title ?? (collapsed ? label : undefined)}
    className={`${item} ${collapsed ? 'justify-center' : ''} ${pressed ? 'bg-surface-2 text-text' : ''}`}
  >
    <Icon size={16} strokeWidth={1.5} aria-hidden="true" />
    {!collapsed && <span className="truncate">{label}</span>}
  </button>
);

export const Sidebar: React.FC<SidebarProps> = ({
  current, onSelect, copilotShown, onToggleCopilot, tiled, onToggleView, onSaveLayout, onLoadLayout, onSettings, notice,
}) => {
  const [collapsed, setCollapsed] = useState(initiallyCollapsed);

  const set = useCallback((next: boolean) => {
    setCollapsed(next);
    try {
      localStorage.setItem(COLLAPSED_KEY, String(next));
    } catch {
      // storage unavailable: the choice lasts for this run
    }
  }, []);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const inEditor = event.target instanceof Element && event.target.closest('.monaco-editor');
      if ((event.ctrlKey || event.metaKey) && !event.shiftKey && !event.altKey && event.key.toLowerCase() === 'b' && !inEditor) {
        event.preventDefault();
        set(!collapsed);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [collapsed, set]);

  return (
    <aside
      data-testid="sidebar"
      className={`flex min-h-0 shrink-0 flex-col border-r border-border bg-bg ${collapsed ? 'w-14' : 'w-[260px]'}`}
    >
      <nav aria-label="Workspace sections" className="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto p-2">
        {AREAS.map((area) => {
          const here = area.tabs.some((tab) => tab.id === current);
          if (collapsed) {
            return (
              <button
                key={area.id}
                type="button"
                aria-label={area.label}
                title={area.label}
                aria-current={here ? 'true' : undefined}
                onClick={() => {
                  set(false);
                  if (!here) onSelect(area.tabs[0].id);
                }}
                className={`${item} justify-center ${here ? 'bg-surface-2 text-text' : ''}`}
              >
                <area.icon size={20} strokeWidth={1.5} aria-hidden="true" />
              </button>
            );
          }
          return (
            <div key={area.id} data-testid={`area-${area.id}`} className="flex flex-col pb-2">
              <h2 className="flex h-8 items-center gap-2 px-2 text-xs font-medium text-text-3">
                <area.icon size={16} strokeWidth={1.5} aria-hidden="true" />
                {area.label}
              </h2>
              {area.tabs.map((tab) => (
                <button
                  key={tab.id}
                  type="button"
                  onClick={() => onSelect(tab.id)}
                  aria-current={current === tab.id ? 'page' : undefined}
                  data-testid={`tab-${tab.id}`}
                  className={`${item} pl-8 ${current === tab.id ? 'bg-surface-2 font-medium text-text' : ''}`}
                >
                  <span className="truncate">{tab.label}</span>
                </button>
              ))}
            </div>
          );
        })}
      </nav>

      <div className="flex shrink-0 flex-col border-t border-border p-2">
        {!collapsed && notice}
        <div className={collapsed ? 'flex flex-col' : 'grid grid-cols-2'}>
          <Action icon={MessageSquare} label="Copilot" collapsed={collapsed} onClick={onToggleCopilot} testId="copilot-launch" pressed={copilotShown} title={copilotShown ? 'Hide the Copilot (Ctrl+Shift+A)' : 'Show the Copilot (Ctrl+Shift+A)'} />
          <Action icon={tiled ? LayoutGrid : Square} label={tiled ? 'Tiles' : 'Focus'} collapsed={collapsed} onClick={onToggleView} testId="view-mode-toggle" pressed={tiled} title={tiled ? 'Switch to single-panel focus view' : 'Switch to tiled multi-panel view'} />
          <Action icon={Save} label="Save layout" collapsed={collapsed} onClick={onSaveLayout} testId="workspace-save-layout" />
          <Action icon={FolderOpen} label="Load layout" collapsed={collapsed} onClick={onLoadLayout} testId="workspace-load-layout" />
          <Action icon={Settings} label="Settings" collapsed={collapsed} onClick={onSettings} testId="open-settings" />
          <Action icon={collapsed ? PanelLeftOpen : PanelLeftClose} label={collapsed ? 'Expand' : 'Collapse'} collapsed={collapsed} onClick={() => set(!collapsed)} testId="sidebar-toggle" title="Toggle the sidebar (Ctrl+B)" />
        </div>
      </div>
    </aside>
  );
};
