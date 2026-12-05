import React, { useRef } from 'react';
import * as AlertDialog from '@radix-ui/react-alert-dialog';
import { cn } from '../../lib/cn';
import { Button } from '../ui/button';

interface ConfirmDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: React.ReactNode;
  /** Inputs and detail under the description. */
  children?: React.ReactNode;
  confirmLabel: string;
  onConfirm: () => void;
  cancelLabel?: string;
  /** The action cannot be undone or puts money at risk. */
  dangerous?: boolean;
  confirmDisabled?: boolean;
  busy?: boolean;
  error?: string | null;
  /** What is being confirmed reaches a real market, or only the simulator. */
  mode?: 'paper' | 'live';
  /** Focused on opening instead of Cancel. Use only where confirming is not the next key press. */
  initialFocus?: React.RefObject<HTMLElement>;
  cancelRef?: React.Ref<HTMLButtonElement>;
  testIds?: { content?: string; confirm?: string; cancel?: string };
}

/** Ask before an action that matters. Escape and Cancel leave everything as it was. */
export const ConfirmDialog: React.FC<ConfirmDialogProps> = ({
  open, onOpenChange, title, description, children, confirmLabel, onConfirm, cancelLabel = 'Cancel',
  dangerous, confirmDisabled, busy, error, mode, initialFocus, cancelRef, testIds,
}) => {
  // Opened from state rather than a trigger, so where focus came from is remembered here.
  const opener = useRef<Element | null>(null);
  return (
    <AlertDialog.Root open={open} onOpenChange={(next) => { if (next || !busy) onOpenChange(next); }}>
      <AlertDialog.Portal>
        <AlertDialog.Overlay className="fixed inset-0 z-confirm bg-scrim/40" />
        <AlertDialog.Content
          onOpenAutoFocus={(event) => {
            opener.current = document.activeElement;
            if (initialFocus?.current) {
              event.preventDefault();
              initialFocus.current.focus();
            }
          }}
          onCloseAutoFocus={(event) => {
            const from = opener.current;
            if (from instanceof HTMLElement && from.isConnected) {
              event.preventDefault();
              from.focus();
            }
          }}
          className={cn(
            'fixed left-1/2 top-1/2 z-confirm max-h-screen w-[min(28rem,calc(100vw-2rem))] -translate-x-1/2 -translate-y-1/2 overflow-y-auto rounded-lg border border-border bg-surface p-6 shadow-overlay',
            mode === 'live' && 'border-2 border-danger',
          )}
          data-testid={testIds?.content}
          data-mode={mode}
        >
          <AlertDialog.Title className="text-xl font-semibold text-text">{title}</AlertDialog.Title>
          <AlertDialog.Description asChild>
            <div className="mt-3 text-sm text-text-2">{description}</div>
          </AlertDialog.Description>
          {children}
          {error && <p role="alert" className="mt-3 break-words text-sm text-danger">{error}</p>}
          <div className="mt-6 flex justify-end gap-2">
            <AlertDialog.Cancel asChild>
              <Button ref={cancelRef} disabled={busy} data-testid={testIds?.cancel ?? 'confirm-cancel'}>{cancelLabel}</Button>
            </AlertDialog.Cancel>
            {/* The second click of a double click is not a second decision. */}
            <Button variant={dangerous ? 'danger' : 'primary'} disabled={busy || confirmDisabled} onClick={(event) => { if (event.detail <= 1) onConfirm(); }} data-testid={testIds?.confirm ?? 'confirm-accept'}>
              {confirmLabel}
            </Button>
          </div>
        </AlertDialog.Content>
      </AlertDialog.Portal>
    </AlertDialog.Root>
  );
};
