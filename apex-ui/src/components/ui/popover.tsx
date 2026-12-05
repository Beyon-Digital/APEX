import React from 'react';
import * as Primitive from '@radix-ui/react-popover';
import { cn } from '../../lib/cn';

export const Popover = Primitive.Root;
export const PopoverTrigger = Primitive.Trigger;

export const PopoverContent = React.forwardRef<React.ElementRef<typeof Primitive.Content>, React.ComponentPropsWithoutRef<typeof Primitive.Content>>(
  ({ className, ...props }, ref) => (
    <Primitive.Portal>
      <Primitive.Content
        ref={ref}
        align="start"
        sideOffset={4}
        collisionPadding={8}
        className={cn('z-overlay w-64 rounded border border-border bg-surface p-4 text-sm text-text shadow-overlay', className)}
        {...props}
      />
    </Primitive.Portal>
  ),
);
PopoverContent.displayName = 'PopoverContent';
