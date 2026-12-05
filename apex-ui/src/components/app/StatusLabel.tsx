import React from 'react';
import { CircleAlert, CircleCheck, CircleMinus } from 'lucide-react';
import { cn } from '../../lib/cn';

/** `bad` is broken, `attention` needs a look. There is no warning colour: words and an icon carry it. */
export type Tone = 'ok' | 'attention' | 'bad' | 'off';

const ICONS: Record<Tone, { icon: typeof CircleCheck; className: string }> = {
  ok: { icon: CircleCheck, className: 'text-success' },
  attention: { icon: CircleAlert, className: 'text-text-2' },
  bad: { icon: CircleAlert, className: 'text-danger' },
  off: { icon: CircleMinus, className: 'text-text-3' },
};

interface Props {
  tone: Tone;
  children: React.ReactNode;
  /** One line, cut with an ellipsis. */
  truncate?: boolean;
  testId?: string;
  code?: string;
  /** Classes for the words. */
  className?: string;
}

/** A state in words with its icon, so it never rests on colour alone. */
export const StatusLabel: React.FC<Props> = ({ tone, children, truncate, testId, code, className }) => {
  const { icon: Icon, className: iconClass } = ICONS[tone];
  return (
    <span className="inline-flex max-w-full items-center gap-1 align-middle" data-testid={testId} data-state={code}>
      <Icon size={16} strokeWidth={1.5} aria-hidden="true" className={cn('shrink-0', iconClass)} />
      <span className={cn(truncate && 'truncate', tone === 'bad' && 'text-danger', tone === 'off' && 'text-text-3', className)}>{children}</span>
    </span>
  );
};
