import { expect, test } from '@playwright/test';
import { compare, countSource } from '../scripts/check-design.mjs';

test.describe('Design rules check', () => {
  test('counts each kind of off-spec styling', () => {
    const source = `
      const colour = '#1f1e1b';
      <div className="w-[260px] text-[11px] border-[var(--border-color)] uppercase" />
      <button type="button">Go</button>
      <select><option /></select>
    `;
    expect(countSource('src/components/trading/Panel.tsx', source)).toEqual({ hex: 1, arbitrary: 3, uppercase: 1, rawControl: 2, accentTint: 0 });
  });

  test('allows what the spec allows', () => {
    const source = `<Tabs className="data-[state=active]:bg-surface-2 [&_h2]:text-xs w-[min(40rem,100%)]" />
      const upper = symbol.toUpperCase();`;
    expect(countSource('src/components/trading/Panel.tsx', source)).toEqual({ hex: 0, arbitrary: 0, uppercase: 0, rawControl: 0, accentTint: 0 });
  });

  test('the shared controls are where raw elements belong', () => {
    expect(countSource('src/components/ui/button.tsx', '<button />').rawControl).toBe(0);
  });

  test('a tinted accent fill behind accent text is counted', () => {
    expect(countSource('src/a.tsx', `'bg-accent/15 text-accent'`).accentTint).toBe(1);
    expect(countSource('src/a.tsx', `'bg-accent/40'`).accentTint).toBe(0);
  });

  test('fails on anything new, and asks for the allowance to be lowered once fixed', () => {
    const none = { hex: 0, arbitrary: 0, uppercase: 0, rawControl: 0, accentTint: 0 };
    const baseline = { 'src/old.tsx': { ...none, arbitrary: 3 } };

    expect(compare(baseline, { 'src/old.tsx': { ...none, arbitrary: 3 } })).toEqual({ worse: [], better: [] });
    expect(compare(baseline, { 'src/old.tsx': { ...none, arbitrary: 4 } }).worse).toEqual(['src/old.tsx: arbitrary 4, allowed 3']);
    expect(compare(baseline, { 'src/old.tsx': { ...none, arbitrary: 3 }, 'src/new.tsx': { ...none, rawControl: 1 } }).worse).toEqual(['src/new.tsx: rawControl 1, allowed 0']);
    expect(compare(baseline, { 'src/old.tsx': { ...none, arbitrary: 1 } }).better).toEqual(['src/old.tsx: arbitrary 1, allowed 3']);
    expect(compare(baseline, {}).better).toEqual(['src/old.tsx: arbitrary 0, allowed 3']);
  });
});
