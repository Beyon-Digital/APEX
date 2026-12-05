# Exceptions to the shared design spec

APEX follows `DESIGN.md`. These are the written exceptions, agreed for a trading terminal.

1. **Market-data grids** (watchlist, order book, blotter, positions, option chain) use 28px rows, 12px text and tabular numerals.
2. **The workspace canvas is full width.**
3. **Chart series** drawn inside a chart canvas may use a small fixed categorical palette, checked for contrast in both themes. Up and down use `--success` and `--danger` and always carry a sign or an arrow.
4. **No warning colour.** Degraded or stale states use a neutral badge with an icon and words; `--danger` is for broken.

## What is checked

- `bun run check:design` holds hex colours, arbitrary Tailwind values, uppercase text, raw form controls outside `components/ui` and tinted accent chips at or below what each older file already had (`scripts/design-baseline.json`). Chart colours in `lib/chartTheme.ts` sit in that file under exception 3.
- `tests/accessibility.spec.ts` runs axe against WCAG 2.1 A and AA in light and dark. The code editor and the ticker tape are left out; the ticker repeats quotes shown elsewhere.
