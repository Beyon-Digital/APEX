import React from 'react';
import type { VariantProps } from 'class-variance-authority';
import { cn } from '../../lib/cn';
import { fieldVariants } from './fieldStyles';

export type SelectProps = Omit<React.SelectHTMLAttributes<HTMLSelectElement>, 'size'> & VariantProps<typeof fieldVariants>;

/** The platform's own select, drawn with the tokens: keyboard and screen reader behaviour come with it. */
export const Select = React.forwardRef<HTMLSelectElement, SelectProps>(({ className, size, ...props }, ref) => (
  <select ref={ref} className={cn(fieldVariants({ size }), className)} {...props} />
));
Select.displayName = 'Select';
