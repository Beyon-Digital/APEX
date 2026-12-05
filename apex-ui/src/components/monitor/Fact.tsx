import React from 'react';

/** One reported figure: its name, its value and, where needed, what it does not say. */
export const Fact: React.FC<{ label: string; children: React.ReactNode; hint?: React.ReactNode; testId?: string }> = ({ label, children, hint, testId }) => (
  <div className="flex flex-wrap items-baseline justify-between gap-x-4 border-b border-border py-2" data-testid={testId}>
    <dt className="text-sm text-text-2">{label}</dt>
    <dd className="min-w-0 break-words text-sm tabular-nums">{children}</dd>
    {hint && <dd className="basis-full text-xs text-text-3">{hint}</dd>}
  </div>
);
