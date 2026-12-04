import { searchSymbols } from './tauri';

/** The one of `symbols` that `text` names, with or without its exchange suffix ("SBIN" is "SBIN.NS"). */
export function matchSymbol(text: string, symbols: string[]): string | undefined {
  const wanted = text.trim().toUpperCase();
  return symbols.find((s) => s.toUpperCase() === wanted)
    ?? symbols.find((s) => s.toUpperCase().split('.')[0] === wanted);
}

/** The symbol typed text refers to, from the watchlist or the instrument search; `null` if it names none. */
export async function resolveSymbol(text: string, watchlist: string[]): Promise<string | null> {
  const wanted = text.trim().toUpperCase();
  const local = matchSymbol(wanted, watchlist);
  if (local) return local;
  try {
    const results = await searchSymbols(wanted);
    return matchSymbol(wanted, results.map((r) => r.symbol)) ?? null;
  } catch {
    // Search is unavailable: take the person at their word rather than block them.
    return wanted;
  }
}
