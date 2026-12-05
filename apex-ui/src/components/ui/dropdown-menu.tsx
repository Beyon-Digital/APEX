import React from 'react';
import * as Menu from '@radix-ui/react-dropdown-menu';
import { Check } from 'lucide-react';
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

const choice = 'relative flex min-h-8 cursor-pointer select-none items-center rounded py-1 pl-8 pr-2 text-sm text-text data-[disabled]:cursor-default data-[disabled]:opacity-50 data-[highlighted]:bg-surface-2';
const tick = (
  <Menu.ItemIndicator className="absolute left-2 flex">
    <Check size={16} strokeWidth={1.5} aria-hidden="true" />
  </Menu.ItemIndicator>
);

export const DropdownMenuCheckboxItem = React.forwardRef<React.ElementRef<typeof Menu.CheckboxItem>, React.ComponentPropsWithoutRef<typeof Menu.CheckboxItem>>(
  ({ className, children, ...props }, ref) => (
    <Menu.CheckboxItem ref={ref} className={cn(choice, className)} {...props}>{tick}{children}</Menu.CheckboxItem>
  ),
);
DropdownMenuCheckboxItem.displayName = 'DropdownMenuCheckboxItem';

export const DropdownMenuRadioGroup = Menu.RadioGroup;

export const DropdownMenuRadioItem = React.forwardRef<React.ElementRef<typeof Menu.RadioItem>, React.ComponentPropsWithoutRef<typeof Menu.RadioItem>>(
  ({ className, children, ...props }, ref) => (
    <Menu.RadioItem ref={ref} className={cn(choice, className)} {...props}>{tick}{children}</Menu.RadioItem>
  ),
);
DropdownMenuRadioItem.displayName = 'DropdownMenuRadioItem';

export const DropdownMenuLabel = ({ children }: { children: React.ReactNode }) => (
  <Menu.Label className="px-2 py-1 text-xs text-text-3">{children}</Menu.Label>
);
