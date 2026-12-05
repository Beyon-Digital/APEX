import React from 'react';
import { CircleAlert } from 'lucide-react';
import { cn } from '../../lib/cn';
import { Button } from '../ui/button';

/** Bars where the content will be, while it is read. */
export const Skeleton: React.FC<{ label: string; lines?: number; testId?: string; className?: string }> = ({ label, lines = 4, testId, className }) => (
  <div role="status" aria-label={label} className={cn('flex flex-col gap-3 p-3', className)} data-testid={testId}>
    {Array.from({ length: lines }, (_, i) => <span key={i} className="block h-4 rounded bg-surface-2" />)}
  </div>
);

interface EmptyProps {
  message: string;
  actionLabel: string;
  onAction: () => void;
  testId?: string;
  actionTestId?: string;
  className?: string;
}

/** Nothing to show: one sentence and one thing to do. */
export const EmptyState: React.FC<EmptyProps> = ({ message, actionLabel, onAction, testId, actionTestId, className }) => (
  <div className={cn('flex flex-col items-center gap-2 p-6 text-center', className)}>
    <p className="max-w-reading text-sm text-text-2" data-testid={testId}>{message}</p>
    <Button size="compact" onClick={onAction} data-testid={actionTestId}>{actionLabel}</Button>
  </div>
);

interface ErrorProps {
  children: React.ReactNode;
  onRetry: () => void;
  testId?: string;
  retryTestId?: string;
  className?: string;
}

/** What failed, in line with the content it is about, and the way to try again. */
export const ErrorNotice: React.FC<ErrorProps> = ({ children, onRetry, testId, retryTestId, className }) => (
  <div role="alert" className={cn('flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-2 text-sm text-text', className)} data-testid={testId}>
    <CircleAlert size={16} strokeWidth={1.5} className="shrink-0 text-danger" aria-hidden="true" />
    <span className="min-w-0 flex-1 basis-48 break-words">{children}</span>
    <Button size="compact" onClick={onRetry} data-testid={retryTestId}>Try again</Button>
  </div>
);
