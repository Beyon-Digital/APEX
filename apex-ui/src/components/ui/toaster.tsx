import React from 'react';
import { Toaster as Sonner } from 'sonner';
import { CircleAlert, CircleCheck, Info } from 'lucide-react';

/** Toasts drawn with the design tokens. State is carried by the icon and words, not colour alone. */
export const Toaster: React.FC = () => (
  <Sonner
    position="bottom-right"
    closeButton
    icons={{
      success: <CircleCheck size={16} strokeWidth={1.5} className="text-success" aria-hidden="true" />,
      error: <CircleAlert size={16} strokeWidth={1.5} className="text-danger" aria-hidden="true" />,
      info: <Info size={16} strokeWidth={1.5} aria-hidden="true" />,
    }}
    toastOptions={{
      unstyled: true,
      classNames: {
        toast: 'pointer-events-auto flex w-full items-start gap-3 rounded border border-border bg-surface p-4 text-sm text-text shadow-overlay',
        title: 'font-medium',
        description: 'mt-1 text-text-2',
        content: 'min-w-0 flex-1 pr-4',
        closeButton: 'absolute right-2 top-2 text-text-3 hover:text-text',
        actionButton: 'mr-4 h-8 shrink-0 rounded border border-border-strong px-3 text-sm font-medium hover:bg-surface-2',
      },
    }}
  />
);
