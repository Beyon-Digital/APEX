import React, { useState } from 'react';
import * as Popover from '@radix-ui/react-popover';
import { Bell } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useAlertHistoryStore } from '../../stores/alertHistoryStore';
import { useNotificationStore } from '../../stores/notificationStore';
import { useWorkspaceStore } from '../../stores/workspaceStore';
import { Button } from '../ui/button';

export const NotificationCentre: React.FC = () => {
  const items = useNotificationStore((s) => s.items);
  const markAllRead = useNotificationStore((s) => s.markAllRead);
  const clear = useNotificationStore((s) => s.clear);
  const setCommandTab = useWorkspaceStore((s) => s.setCommandTab);
  const [open, setOpen] = useState(false);
  const unread = items.filter((n) => !n.read).length;

  return (
    <Popover.Root open={open} onOpenChange={(next) => { setOpen(next); if (!next) markAllRead(); }}>
      <Popover.Trigger asChild>
        <Button
          size="compact"
          variant="ghost"
          data-testid="notifications-open"
          aria-label={unread ? `Notifications, ${unread} unread` : 'Notifications'}
          onClick={() => markAllRead()}
        >
          <Bell size={16} strokeWidth={1.5} aria-hidden="true" />
          {unread > 0 && <span className="rounded-full bg-accent px-1.5 text-xs tabular-nums text-accent-fg" data-testid="notifications-unread">{unread}</span>}
        </Button>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content align="end" sideOffset={8} className="z-overlay flex max-h-[min(32rem,70vh)] w-[min(24rem,calc(100vw-2rem))] flex-col rounded-lg border border-border bg-surface text-sm text-text shadow-overlay">
          <div className="flex h-12 shrink-0 items-center justify-between border-b border-border px-4">
            <h2 className="font-semibold">Notifications</h2>
            {items.length > 0 && <Button size="compact" variant="ghost" onClick={clear} data-testid="notifications-clear">Clear</Button>}
          </div>
          <ul className="min-h-0 flex-1 overflow-y-auto" data-testid="notifications-list">
            {items.length === 0 && <li className="p-4 text-text-2">Nothing yet. Fills, rejections, alerts and halts show up here.</li>}
            {items.map((notice) => (
              <li key={notice.id} className="border-b border-border last:border-0">
                <Button
                  variant="ghost"
                  data-testid="notification-item"
                  disabled={!notice.goTo}
                  onClick={() => {
                    if (!notice.goTo) return;
                    if (notice.goTo === 'alerts') useAlertHistoryStore.getState().reveal();
                    else setCommandTab(notice.goTo);
                    setOpen(false);
                  }}
                  className="h-auto w-full flex-col items-start gap-1 whitespace-normal rounded-none px-4 py-3 text-left font-normal text-text disabled:cursor-default disabled:opacity-100 disabled:hover:bg-transparent"
                >
                  <span className={cn('font-medium', notice.tone === 'danger' && 'text-danger')}>{notice.title}</span>
                  <span className="text-text-2">{notice.detail}</span>
                  <time className="text-xs text-text-3" dateTime={new Date(notice.at).toISOString()}>{new Date(notice.at).toLocaleTimeString()}</time>
                </Button>
              </li>
            ))}
          </ul>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
};
