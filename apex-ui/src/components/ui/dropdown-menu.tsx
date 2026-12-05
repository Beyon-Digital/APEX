import React from 'react';
import * as Menu from '@radix-ui/react-dropdown-menu';
import { cn } from '../../lib/cn';

export const DropdownMenu = Menu.Root;
export const DropdownMenuTrigger = Menu.Trigger;

export const DropdownMenuContent = React.forwardRef<React.ElementRef<typeof Menu.Content>, React.ComponentPropsWithoutRef<typeof Menu.Content>>(
  ({ className, ...props }, ref) => (
    <Menu.Portal>
      <Menu.Content
        ref={ref}
        align="start"
        sideOffset={4}
        className={cn('z-overlay max-h-[min(24rem,60vh)] min-w-48 overflow-y-auto rounded border border-border bg-surface p-1 shadow-overlay', className)}
        {...props}
      />
    </Menu.Portal>
  ),
);
DropdownMenuContent.displayName = 'DropdownMenuContent';

export const DropdownMenuItem = React.forwardRef<React.ElementRef<typeof Menu.Item>, React.ComponentPropsWithoutRef<typeof Menu.Item>>(
  ({ className, ...props }, ref) => (
    <Menu.Item
      ref={ref}
      className={cn('flex h-8 cursor-pointer select-none items-center rounded px-2 text-sm text-text data-[disabled]:cursor-default data-[disabled]:opacity-50 data-[highlighted]:bg-surface-2', className)}
      {...props}
    />
  ),
);
DropdownMenuItem.displayName = 'DropdownMenuItem';
