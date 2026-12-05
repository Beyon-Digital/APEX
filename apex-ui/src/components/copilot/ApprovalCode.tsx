import React from 'react';
import type { ApprovalCodeDto } from '../../lib/types';

/**
 * Python on an approval card: all of it, wrapped so nothing sits off to the side, in a box that
 * scrolls from the keyboard too.
 */
export const ApprovalCode: React.FC<{ code: ApprovalCodeDto }> = ({ code }) => {
  const label = `${code.label} · ${code.lines} ${code.lines === 1 ? 'line' : 'lines'}`;
  return (
    <figure className="mt-2 font-sans" data-testid="copilot-approval-code">
      <figcaption className="mb-1 break-all text-xs text-text-2">{label}</figcaption>
      <pre
        tabIndex={0}
        role="region"
        aria-label={`Code of ${code.label}`}
        className="max-h-64 overflow-y-auto whitespace-pre-wrap break-all rounded border bg-bg p-2 font-mono text-xs text-text focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
      >
        {code.text}
      </pre>
    </figure>
  );
};
