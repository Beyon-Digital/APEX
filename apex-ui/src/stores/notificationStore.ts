import { create } from 'zustand';
import { toast } from 'sonner';
import type { CenterTab } from '../components/workspace/workspaceTabs';

export type NoticeTone = 'info' | 'success' | 'danger';

export interface Notice {
  id: string;
  title: string;
  detail: string;
  tone: NoticeTone;
  at: number;
  read: boolean;
  /** Where to go to find out more: a section, or the fired alerts. */
  goTo?: CenterTab | 'alerts';
}

const KEEP = 100;

interface NotificationState {
  items: Notice[];
  notify: (notice: Pick<Notice, 'title' | 'detail' | 'tone' | 'goTo'>) => void;
  markAllRead: () => void;
  clear: () => void;
}

/** What happened while you were looking elsewhere. Each notice also appears briefly as a toast. */
export const useNotificationStore = create<NotificationState>((set) => ({
  items: [],
  notify: (notice) => {
    const entry: Notice = { ...notice, id: crypto.randomUUID(), at: Date.now(), read: false };
    set((state) => ({ items: [entry, ...state.items].slice(0, KEEP) }));
    const show = notice.tone === 'danger' ? toast.error : notice.tone === 'success' ? toast.success : toast;
    // Bad news stays until dismissed.
    show(notice.title, { description: notice.detail, duration: notice.tone === 'danger' ? 15_000 : 5_000 });
  },
  markAllRead: () => set((state) => ({ items: state.items.map((n) => (n.read ? n : { ...n, read: true })) })),
  clear: () => set({ items: [] }),
}));
