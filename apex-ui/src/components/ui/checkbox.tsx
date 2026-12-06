import React from 'react';
import { cn } from '../../lib/cn';

/**
 * The platform's own checkbox in the accent colour. Where it may not be changed but should still
 * explain itself, pass `aria-disabled` and ignore the change: a disabled box cannot take focus.
 */
export const Checkbox = React.forwardRef<HTMLInputElement, Omit<React.InputHTMLAttributes<HTMLInputElement>, 'type'>>(
  ({ className, ...props }, ref) => (
    <input ref={ref} type="checkbox" className={cn('h-4 w-4 shrink-0 accent-accent disabled:cursor-not-allowed disabled:opacity-50 aria-disabled:cursor-not-allowed aria-disabled:opacity-50', className)} {...props} />
  ),
);
Checkbox.displayName = 'Checkbox';
