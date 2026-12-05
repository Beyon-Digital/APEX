import React, { useRef, useState } from 'react';
import * as Dialog from '@radix-ui/react-dialog';
import { X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { Button } from '../ui/button';
import { PortalContainer } from './portalContainer';

interface ModalProps {
  onClose: () => void;
  title: React.ReactNode;
  children: React.ReactNode;
  /** A side panel against the right edge, for detail read beside the work. */
  side?: boolean;
  testId?: string;
  closeLabel?: string;
  closeTestId?: string;
  /** Only Escape and the buttons close it: for questions a stray click must not answer. */
  keepOnOutsideClick?: boolean;
}

/**
 * A dialog or side panel (Radix): focus is held inside, Escape closes it and focus goes back to
 * where it came from. Mounted only while open. Asking before an action is `ConfirmDialog`.
 */
export const Modal: React.FC<ModalProps> = ({ onClose, title, children, side, testId, closeLabel = 'Close', closeTestId, keepOnOutsideClick }) => {
  // Opened from state rather than a trigger, so where focus came from is remembered here.
  const opener = useRef<Element | null>(null);
  const [content, setContent] = useState<HTMLDivElement | null>(null);
  return (
    <Dialog.Root open onOpenChange={(open) => { if (!open) onClose(); }}>
      <Dialog.Portal>
        {/* The content sits inside the scrim and is not moved by a transform, so lists that float over it stay in place. */}
        <Dialog.Overlay className={cn('fixed inset-0 z-overlay flex bg-scrim/40', side ? 'justify-end' : 'items-center justify-center p-4')}>
          <Dialog.Content
            ref={setContent}
            aria-describedby={undefined}
            onOpenAutoFocus={(event) => {
              opener.current = document.activeElement;
              // A form starts at its first field rather than at the close button.
              const first = (event.currentTarget as HTMLElement | null)?.querySelector<HTMLElement>('[data-autofocus]');
              if (first) {
                event.preventDefault();
                first.focus();
              }
            }}
            onCloseAutoFocus={(event) => {
              const from = opener.current;
              if (from instanceof HTMLElement && from.isConnected) {
                event.preventDefault();
                from.focus();
              }
            }}
            // The first Escape closes what is open inside (a list of suggestions, another panel), not the whole dialog.
            onEscapeKeyDown={(event) => {
              const active = document.activeElement;
              const list = active?.getAttribute('role') === 'combobox' && active.getAttribute('aria-expanded') === 'true';
              if (list || content?.querySelector('[data-nested-dialog]')) event.preventDefault();
            }}
            onInteractOutside={keepOnOutsideClick ? (event) => event.preventDefault() : undefined}
            className={cn(
              'flex min-h-0 w-full flex-col border-border bg-surface text-text shadow-overlay',
              side ? 'h-full max-w-lg border-l' : 'max-h-full max-w-md rounded-lg border',
            )}
            data-testid={testId}
          >
            <div className="flex shrink-0 items-center justify-between gap-3 border-b border-border py-3 pl-6 pr-4">
              <Dialog.Title className="min-w-0 break-words text-xl font-semibold">{title}</Dialog.Title>
              <Dialog.Close asChild>
                <Button variant="ghost" size="icon" aria-label={closeLabel} data-testid={closeTestId}><X size={20} strokeWidth={1.5} aria-hidden="true" /></Button>
              </Dialog.Close>
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto px-6 py-4">
              <PortalContainer.Provider value={content}>{children}</PortalContainer.Provider>
            </div>
          </Dialog.Content>
        </Dialog.Overlay>
      </Dialog.Portal>
    </Dialog.Root>
  );
};
