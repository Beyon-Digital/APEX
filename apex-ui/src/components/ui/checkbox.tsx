import React from 'react';
import { cn } from '../../lib/cn';

export type CheckboxProps = Omit<React.InputHTMLAttributes<HTMLInputElement>, 'type'>;

/** The platform's own checkbox, tinted with the accent. Wrap it in a `label` with its words. */
export const Checkbox = React.forwardRef<HTMLInputElement, CheckboxProps>(({ className, ...props }, ref) => (
  <input ref={ref} type="checkbox" className={cn('h-4 w-4 shrink-0 accent-accent disabled:cursor-not-allowed disabled:opacity-50', className)} {...props} />
));
Checkbox.displayName = 'Checkbox';
