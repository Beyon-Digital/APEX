import { Activity, ArrowLeftRight, Hammer, Play, Search, type LucideIcon } from 'lucide-react';
import type { CenterTab } from './workspaceTabs';

interface Area {
  id: string;
  label: string;
  icon: LucideIcon;
  tabs: { id: CenterTab; label: string }[];
}

/** Sections grouped by the job they belong to: trade, research an idea, build it, run it, watch it. */
export const AREAS: Area[] = [
  { id: 'trade', label: 'Trade', icon: ArrowLeftRight, tabs: [
    { id: 'chart', label: 'Chart' }, { id: 'blotter', label: 'Blotter' }, { id: 'book', label: 'Order book' },
  ] },
  { id: 'research', label: 'Research', icon: Search, tabs: [
    { id: 'market', label: 'Market' }, { id: 'scanner', label: 'Scanner' }, { id: 'news', label: 'News' },
    { id: 'analytics', label: 'Analytics' }, { id: 'graph', label: 'Correlation graph' },
    { id: 'notebook', label: 'Notebook' }, { id: 'data', label: 'Stored data' },
  ] },
  { id: 'build', label: 'Build', icon: Hammer, tabs: [
    { id: 'strategy', label: 'Strategy IDE' }, { id: 'backtest', label: 'Backtest' }, { id: 'ml', label: 'ML workbench' },
  ] },
  { id: 'run', label: 'Run', icon: Play, tabs: [{ id: 'automations', label: 'Automations' }] },
  { id: 'monitor', label: 'Monitor', icon: Activity, tabs: [
    { id: 'activity', label: 'Activity' }, { id: 'health', label: 'Health' },
  ] },
];
