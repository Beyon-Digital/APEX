/** @type {import('tailwindcss').Config} */
const token = (name) => `rgb(var(--${name}-rgb) / <alpha-value>)`;

export default {
  content: ['./index.html', './src/**/*.{js,ts,jsx,tsx}'],
  darkMode: 'class',
  theme: {
    // Replaced, not extended: colours outside the design tokens do not compile.
    colors: {
      transparent: 'transparent',
      current: 'currentColor',
      inherit: 'inherit',
      scrim: 'rgb(0 0 0 / <alpha-value>)',
      bg: token('bg'),
      surface: {
        DEFAULT: token('surface'),
        2: token('surface-2'),
        // Old names, until every panel has moved.
        0: token('bg'),
        1: token('surface'),
        3: token('border'),
      },
      border: { DEFAULT: token('border'), strong: token('border-strong') },
      text: {
        DEFAULT: token('text'),
        2: token('text-2'),
        3: token('text-3'),
        primary: token('text'),
        secondary: token('text-2'),
        muted: token('text-3'),
      },
      accent: { DEFAULT: token('accent'), hover: token('accent-hover'), fg: token('accent-fg') },
      danger: token('danger'),
      success: token('success'),
      // Old names.
      bull: token('success'),
      bear: token('danger'),
      error: token('danger'),
      muted: token('text-3'),
      warning: token('text-2'),
      'on-bull': token('accent-fg'),
      'on-bear': token('accent-fg'),
      'on-accent': token('accent-fg'),
      primary: { 400: token('accent'), 500: token('accent'), 600: token('accent-hover') },
    },
    fontFamily: {
      sans: ['Inter', 'system-ui', '-apple-system', 'Segoe UI', 'sans-serif'],
      mono: ['JetBrains Mono', 'ui-monospace', 'monospace'],
    },
    fontWeight: { normal: '400', medium: '500', semibold: '600', bold: '600' },
    borderRadius: { none: '0', sm: '8px', DEFAULT: '8px', md: '8px', lg: '12px', xl: '12px', full: '9999px' },
    extend: {
      letterSpacing: { heading: '-0.01em' },
      width: { sidebar: '260px' },
      /** Where the command palette sits. */
      inset: { palette: '12vh' },
      /** Popovers and the palette sit above panels; a confirmation sits above them. */
      zIndex: { overlay: '90', confirm: '100' },
      /** The reading column and the widest app content, from the design spec. */
      maxWidth: { reading: '720px', content: '1120px' },
      borderColor: { DEFAULT: 'var(--border)' },
      ringColor: { DEFAULT: 'var(--accent)' },
      boxShadow: {
        overlay: 'var(--shadow-overlay)',
        lg: 'var(--shadow-overlay)',
        xl: 'var(--shadow-overlay)',
      },
    },
  },
  plugins: [],
};
