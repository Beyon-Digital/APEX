import React from 'react';
import type { VariantProps } from 'class-variance-authority';
import { cn } from '../../lib/cn';
import { fieldVariants } from './fieldStyles';

export type InputProps = Omit<React.InputHTMLAttributes<HTMLInputElement>, 'size'> & VariantProps<typeof fieldVariants>;

export const Input = React.forwardRef<HTMLInputElement, InputProps>(({ className, size, type = 'text', ...props }, ref) => (
  <input ref={ref} type={type} className={cn(fieldVariants({ size }), className)} {...props} />
));
Input.displayName = 'Input';
