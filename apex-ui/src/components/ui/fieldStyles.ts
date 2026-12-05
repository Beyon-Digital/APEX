import { cva } from 'class-variance-authority';

/** Text inputs and selects from the shared design spec: 40px, or 32px where space is tight (desktop). */
export const fieldVariants = cva(
  'w-full min-w-0 rounded border border-border-strong bg-surface text-text placeholder:text-text-3 disabled:cursor-not-allowed disabled:opacity-50 aria-[invalid=true]:border-danger',
  {
    variants: {
      size: {
        default: 'h-10 px-3 text-base',
        compact: 'h-8 px-2 text-sm',
      },
    },
    defaultVariants: { size: 'default' },
  },
);
