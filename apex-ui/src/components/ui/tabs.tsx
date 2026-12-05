import React from 'react';
import * as Primitive from '@radix-ui/react-tabs';
import { cn } from '../../lib/cn';

export const Tabs = Primitive.Root;
export const TabsList = Primitive.List;
export const TabsContent = Primitive.Content;

export const TabsTrigger = React.forwardRef<React.ElementRef<typeof Primitive.Trigger>, React.ComponentPropsWithoutRef<typeof Primitive.Trigger>>(
  ({ className, ...props }, ref) => (
    <Primitive.Trigger
      ref={ref}
      className={cn('h-8 shrink-0 rounded px-2 text-sm text-text-2 hover:bg-surface-2 data-[state=active]:bg-surface-2 data-[state=active]:font-medium data-[state=active]:text-text', className)}
      {...props}
    />
  ),
);
TabsTrigger.displayName = 'TabsTrigger';
