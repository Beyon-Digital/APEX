import React, { useEffect, useState } from 'react';
import { useNavStore } from '../../stores/navStore';
import { IntegrityView, LedgerBadge } from '../audit/LedgerBadge';
import { OrderTimeline } from '../audit/OrderTimeline';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '../ui/tabs';
import { ActivityLog } from './ActivityLog';
import { useActivityLog } from './useActivityLog';

type View = 'activity' | 'orders' | 'integrity';
const VIEWS: { id: View; label: string }[] = [
  { id: 'activity', label: 'Activity' },
  { id: 'orders', label: 'Orders' },
  { id: 'integrity', label: 'Integrity' },
];

const content = 'flex min-h-0 flex-1 flex-col data-[state=inactive]:hidden';

/** What happened: the activity log, every order's audit timeline and the check that nothing was altered. */
export const ActivityPanel: React.FC = () => {
  const [view, setView] = useState<View>('activity');
  const log = useActivityLog();
  const request = useNavStore((s) => s.request);
  const clearRequest = useNavStore((s) => s.clear);
  const { set } = log;

  // "Show only this model's activity" arrives as a navigation request.
  useEffect(() => {
    if (request?.kind !== 'activity') return;
    setView('activity');
    set({ target: request.id });
    clearRequest(request.nonce);
  }, [request, clearRequest, set]);

  return (
    <Tabs value={view} onValueChange={(value) => setView(value as View)} className="flex h-full min-h-0 flex-col text-text" data-testid="activity-panel">
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border px-3 py-2" data-testid="activity-views">
        <TabsList aria-label="Activity views" className="flex gap-1">
          {VIEWS.map((v) => <TabsTrigger key={v.id} value={v.id} data-testid={`activity-view-${v.id}`}>{v.label}</TabsTrigger>)}
        </TabsList>
        {/* The integrity view has its own Verify button and says the same at length. */}
        <LedgerBadge onOpen={() => setView('integrity')} compact={view === 'integrity'} />
      </div>
      <TabsContent value="activity" className={content}><ActivityLog log={log} /></TabsContent>
      <TabsContent value="orders" className={content}><OrderTimeline /></TabsContent>
      <TabsContent value="integrity" className={content}><IntegrityView /></TabsContent>
    </Tabs>
  );
};
