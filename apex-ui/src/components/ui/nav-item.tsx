import React from 'react';
import { cn } from '../../lib/cn';

/** One row of the sidebar: 36px, quiet until hovered, filled when it is where you are. */
export const NavItem = React.forwardRef<HTMLButtonElement, React.ButtonHTMLAttributes<HTMLButtonElement> & { selected?: boolean }>(
  ({ className, selected, type, ...props }, ref) => (
    <button
      ref={ref}
      type={type ?? 'button'}
      className={cn('flex h-9 shrink-0 items-center gap-2 rounded px-2 text-sm text-text-2 hover:bg-surface-2 hover:text-text', selected && 'bg-surface-2 text-text', className)}
      {...props}
    />
  ),
);
NavItem.displayName = 'NavItem';
