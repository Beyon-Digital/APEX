import React from 'react';
import * as AlertDialog from '@radix-ui/react-alert-dialog';
import { Button } from '../ui/button';

interface ConfirmDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: React.ReactNode;
  confirmLabel: string;
  onConfirm: () => void;
  /** The action cannot be undone or puts money at risk. */
  dangerous?: boolean;
  busy?: boolean;
  error?: string | null;
}

/** Ask before an action that matters. Escape and Cancel leave everything as it was. */
export const ConfirmDialog: React.FC<ConfirmDialogProps> = ({
  open, onOpenChange, title, description, confirmLabel, onConfirm, dangerous, busy, error,
}) => (
  <AlertDialog.Root open={open} onOpenChange={onOpenChange}>
    <AlertDialog.Portal>
      <AlertDialog.Overlay className="fixed inset-0 z-confirm bg-scrim/40" />
      <AlertDialog.Content className="fixed left-1/2 top-1/2 z-confirm w-[min(28rem,calc(100vw-2rem))] -translate-x-1/2 -translate-y-1/2 rounded-lg border border-border bg-surface p-6 shadow-overlay">
        <AlertDialog.Title className="text-xl font-semibold text-text">{title}</AlertDialog.Title>
        <AlertDialog.Description asChild>
          <div className="mt-3 text-sm text-text-2">{description}</div>
        </AlertDialog.Description>
        {error && <p role="alert" className="mt-3 text-sm text-danger">{error}</p>}
        <div className="mt-6 flex justify-end gap-2">
          <AlertDialog.Cancel asChild>
            <Button data-testid="confirm-cancel">Cancel</Button>
          </AlertDialog.Cancel>
          <Button variant={dangerous ? 'danger' : 'primary'} disabled={busy} onClick={onConfirm} data-testid="confirm-accept">
            {confirmLabel}
          </Button>
        </div>
      </AlertDialog.Content>
    </AlertDialog.Portal>
  </AlertDialog.Root>
);
