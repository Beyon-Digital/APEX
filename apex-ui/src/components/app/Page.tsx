import React, { useEffect, useRef } from 'react';
import { ArrowLeft } from 'lucide-react';
import { Button } from '../ui/button';

interface Props {
  title: string;
  onClose: () => void;
  closeLabel: string;
  testId: string;
  closeTestId: string;
  children: React.ReactNode;
}

/**
 * A page shown in place of the workspace. Focus goes to its heading as it opens, and back to where
 * it came from when it closes, unless it has moved on. Rendered only while open.
 */
export const Page: React.FC<Props> = ({ title, onClose, closeLabel, testId, closeTestId, children }) => {
  const heading = useRef<HTMLHeadingElement>(null);
  const returnTo = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (document.activeElement !== heading.current) returnTo.current = document.activeElement as HTMLElement | null;
    heading.current?.focus();
    return () => {
      if (document.activeElement === document.body) returnTo.current?.focus();
    };
  }, []);
  const titleId = `${testId}-title`;

  return (
    <section data-testid={testId} aria-labelledby={titleId} className="absolute inset-0 z-40 flex flex-col bg-bg">
      <header className="flex shrink-0 items-center gap-3 border-b border-border px-4 py-3 md:px-6">
        <Button variant="ghost" size="icon" aria-label={closeLabel} title="Back to the workspace" onClick={onClose} data-testid={closeTestId}>
          <ArrowLeft size={20} strokeWidth={1.5} aria-hidden="true" />
        </Button>
        <h1 id={titleId} ref={heading} tabIndex={-1} className="text-2xl font-semibold tracking-heading text-text">{title}</h1>
      </header>
      {children}
    </section>
  );
};
