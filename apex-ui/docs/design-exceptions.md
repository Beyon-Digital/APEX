# Design exceptions

APEX follows the shared design specification (`~/.agents/DESIGN.md`). These are its agreed departures.

1. **Market-data grids** (watchlist, order book, blotter, positions, option chain) may use 28px rows,
   12px text and tabular numerals.
2. **The workspace canvas is full width**, not capped at 1120px.
3. **Chart series** inside a chart canvas may use a small fixed categorical palette. Up and down use
   `--success` and `--danger` and always carry a sign or an arrow.
4. **There is no warning colour.** Degraded or stale states use neutral text with an icon and words;
   `--danger` means broken.

## Migration state

Panels are moving to the tokens one area at a time. Until that finishes:

- Old colour names (`surface-0..3`, `text-primary`, `bull`, `bear`, `warning`, `primary-*`) remain as
  aliases in `tailwind.config.js` and `src/theme/tokens.css`. Do not use them in new code.
- The spacing and type scales are not yet enforced by Tailwind, because unmigrated panels still use
  off-scale sizes.
- The layout is not yet usable below about 1024px.
