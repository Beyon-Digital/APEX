import { cva } from 'class-variance-authority';

/** Button looks from the shared design spec. One primary action per view. */
export const buttonVariants = cva(
  'inline-flex shrink-0 items-center justify-center gap-2 whitespace-nowrap rounded text-sm font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-50',
  {
    variants: {
      variant: {
        primary: 'bg-accent text-accent-fg hover:bg-accent-hover',
        secondary: 'border border-border-strong text-text hover:bg-surface-2',
        ghost: 'text-text-2 hover:bg-surface-2 hover:text-text',
        destructive: 'border border-border-strong text-danger hover:bg-surface-2',
        /** Only for the final button of a confirmation. */
        danger: 'bg-danger text-accent-fg hover:opacity-90',
      },
      size: {
        default: 'h-10 px-4',
        compact: 'h-8 px-3',
        icon: 'h-8 w-8',
        /** Inside a tile's 20px header. */
        tile: 'h-5 w-5',
        /** Inside a 28px market-data row. */
        row: 'h-6 w-6',
      },
    },
    defaultVariants: { variant: 'secondary', size: 'default' },
  },
);
