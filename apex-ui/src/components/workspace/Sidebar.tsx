import React, { useEffect } from 'react';
import {
  FolderOpen, LayoutGrid, MessageSquare, PanelLeftClose, PanelLeftOpen, Plug, Save, Settings, Square, type LucideIcon,
} from 'lucide-react';
import { AREAS } from './areas';
import type { CenterTab } from './workspaceTabs';
import { useUiStore } from '../../stores/uiStore';
import { NavItem } from '../ui/nav-item';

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
  onConnections: () => void;
  /** A short confirmation to show above the actions. */
  notice?: React.ReactNode;
}

const Action: React.FC<{
  icon: LucideIcon;
  label: string;
  collapsed: boolean;
  onClick: () => void;
  testId: string;
  title?: string;
  pressed?: boolean;
  /** This action is the page being shown. */
  current?: boolean;
}> = ({ icon: Icon, label, collapsed, onClick, testId, title, pressed, current }) => (
  <NavItem
    onClick={onClick}
    data-testid={testId}
    aria-label={collapsed ? label : undefined}
    aria-pressed={pressed}
    aria-current={current ? 'page' : undefined}
    title={title ?? (collapsed ? label : undefined)}
    selected={pressed || current}
    className={collapsed ? 'justify-center' : undefined}
  >
    <Icon size={16} strokeWidth={1.5} aria-hidden="true" />
    {!collapsed && <span className="truncate">{label}</span>}
  </NavItem>
);

export const Sidebar: React.FC<SidebarProps> = ({
  current, onSelect, copilotShown, onToggleCopilot, tiled, onToggleView, onSaveLayout, onLoadLayout, onSettings, onConnections, notice,
}) => {
  const collapsed = useUiStore((s) => s.sidebarCollapsed);
  const set = useUiStore((s) => s.setSidebarCollapsed);
  const page = useUiStore((s) => s.page);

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
      className={`flex min-h-0 shrink-0 flex-col border-r border-border bg-bg ${collapsed ? 'w-14' : 'w-sidebar'}`}
    >
      <nav aria-label="Workspace sections" className="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto p-2">
        {AREAS.map((area) => {
          const holdsCurrent = area.tabs.some((tab) => tab.id === current);
          const here = holdsCurrent && page === null;
          if (collapsed) {
            return (
              <NavItem
                key={area.id}
                aria-label={area.label}
                title={area.label}
                aria-current={here ? 'true' : undefined}
                onClick={() => {
                  set(false);
                  if (!here) onSelect(holdsCurrent ? current : area.tabs[0].id);
                }}
                selected={here}
                className="justify-center"
              >
                <area.icon size={20} strokeWidth={1.5} aria-hidden="true" />
              </NavItem>
            );
          }
          return (
            <div key={area.id} data-testid={`area-${area.id}`} className="flex flex-col pb-2">
              <h2 className="flex h-8 items-center gap-2 px-2 text-xs font-medium text-text-3">
                <area.icon size={16} strokeWidth={1.5} aria-hidden="true" />
                {area.label}
              </h2>
              {area.tabs.map((tab) => (
                <NavItem
                  key={tab.id}
                  onClick={() => onSelect(tab.id)}
                  aria-current={current === tab.id && page === null ? 'page' : undefined}
                  data-testid={`tab-${tab.id}`}
                  selected={current === tab.id && page === null}
                  className={current === tab.id && page === null ? 'pl-8 font-medium' : 'pl-8'}
                >
                  <span className="truncate">{tab.label}</span>
                </NavItem>
              ))}
            </div>
          );
        })}
      </nav>

      <div className="flex shrink-0 flex-col border-t border-border p-2">
        {!collapsed && notice}
        <Action icon={Plug} label="Connections" collapsed={collapsed} onClick={onConnections} testId="open-connections" title="Where live data comes from and where orders go" current={page === 'connections'} />
        <div className={collapsed ? 'flex flex-col' : 'grid grid-cols-2'}>
          <Action icon={MessageSquare} label="Copilot" collapsed={collapsed} onClick={onToggleCopilot} testId="copilot-launch" pressed={copilotShown} title={copilotShown ? 'Hide the Copilot (Ctrl+Shift+A)' : 'Show the Copilot (Ctrl+Shift+A)'} />
          <Action icon={tiled ? LayoutGrid : Square} label={tiled ? 'Tiles' : 'Focus'} collapsed={collapsed} onClick={onToggleView} testId="view-mode-toggle" pressed={tiled} title={tiled ? 'Switch to single-panel focus view' : 'Switch to tiled multi-panel view'} />
          <Action icon={Save} label="Save layout" collapsed={collapsed} onClick={onSaveLayout} testId="workspace-save-layout" />
          <Action icon={FolderOpen} label="Load layout" collapsed={collapsed} onClick={onLoadLayout} testId="workspace-load-layout" />
          <Action icon={Settings} label="Settings" collapsed={collapsed} onClick={onSettings} testId="open-settings" current={page === 'settings'} />
          <Action icon={collapsed ? PanelLeftOpen : PanelLeftClose} label={collapsed ? 'Expand' : 'Collapse'} collapsed={collapsed} onClick={() => set(!collapsed)} testId="sidebar-toggle" title="Toggle the sidebar (Ctrl+B)" />
        </div>
      </div>
    </aside>
  );
};
